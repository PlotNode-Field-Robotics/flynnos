//! The rmcp handler: lists the catalog and hands calls to [`Core`].

use crate::core::{Core, Ident};
use flynnos_items::model::Actor;
use rmcp::{
    ServerHandler,
    model::{
        CallToolRequestParams, CallToolResponse, ErrorData, ListToolsResult,
        PaginatedRequestParams, ServerCapabilities, ServerConfig,
    },
    service::{MaybeSendFuture, RequestContext, RoleServer},
};
use std::sync::Arc;

pub struct FlynnServer<S: disc::Store> {
    pub core: Arc<Core<S>>,
}

impl<S: disc::Store> Clone for FlynnServer<S> {
    fn clone(&self) -> Self {
        FlynnServer {
            core: self.core.clone(),
        }
    }
}

fn clean(s: &str) -> Option<String> {
    let ok = !s.is_empty()
        && s.len() <= 48
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
    ok.then(|| s.to_owned())
}

/// Identity: HTTP headers when the request came over HTTP, else the
/// configured default. Self-asserted; not authenticated.
pub fn ident_of(default: &Option<Actor>, ext: &rmcp::model::Extensions) -> Ident {
    if let Some(parts) = ext.get::<http::request::Parts>() {
        let h = |n: &str| {
            parts
                .headers
                .get(n)
                .and_then(|v| v.to_str().ok())
                .and_then(clean)
        };
        return match h("x-flynnos-agent") {
            Some(agent) => Ident {
                actor: Some(Actor {
                    agent,
                    session: h("x-flynnos-session").unwrap_or_else(|| "http".into()),
                }),
            },
            None => Ident { actor: None },
        };
    }
    Ident {
        actor: default.clone(),
    }
}

impl<S> ServerHandler for FlynnServer<S>
where
    S: disc::Store + Send + 'static,
    S::Error: std::fmt::Debug,
{
    fn get_info(&self) -> ServerConfig {
        let mut info = ServerConfig::new(ServerCapabilities::builder().enable_tools().build());
        info.server_info.name = "flynnos-mcp".into();
        info.server_info.version = env!("CARGO_PKG_VERSION").into();
        info.instructions = Some(self.core.instructions());
        info
    }

    fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<ListToolsResult, ErrorData>> + MaybeSendFuture + '_ {
        let tools = self.core.catalog.iter().map(|t| t.to_tool()).collect();
        std::future::ready(Ok(ListToolsResult {
            tools,
            ..Default::default()
        }))
    }

    fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<CallToolResponse, ErrorData>> + MaybeSendFuture + '_ {
        let who = ident_of(&self.core.cfg.default_actor, &context.extensions);
        let core = self.core.clone();
        let meta = crate::activity::meta_of(&request, &context);
        async move {
            if !core.knows(&request.name) {
                core.note_refused(&request.name, &who, "unknown_tool");
                core.record_unknown_tool(&who, &meta);
                return Err(ErrorData::invalid_params(
                    format!("unknown tool {}", request.name),
                    None,
                ));
            }
            // counted until the call itself is done, even if this future is dropped
            let flight = crate::core::InFlight::new(&core.calls_in_flight);
            let r = tokio::task::spawn_blocking(move || {
                let _flight = flight;
                core.call_with(&request.name, request.arguments, &who, &meta)
            })
            .await
            .map_err(|e| ErrorData::internal_error(format!("tool task failed: {e}"), None))?;
            Ok(CallToolResponse::Complete(r))
        }
    }

    fn get_tool(&self, name: &str) -> Option<rmcp::model::Tool> {
        self.core
            .catalog
            .iter()
            .find(|t| t.name == name)
            .map(|t| t.to_tool())
    }
}
