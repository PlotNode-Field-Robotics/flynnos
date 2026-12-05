//! The rmcp handler: lists the catalog and hands calls to [`Core`].

use crate::core::{Core, Ident};
use crate::deferred;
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

/// One page of tools/list: the core profile first, then (cursor
/// [`deferred::CURSOR`]) the deferred tools (tickets-spec §8.1).
pub fn list_page<S: disc::Store>(
    core: &Core<S>,
    cursor: Option<&str>,
) -> Result<ListToolsResult, ErrorData>
where
    S::Error: std::fmt::Debug,
{
    let (defs, next) = match cursor {
        None => (
            &core.catalog,
            (!core.deferred.is_empty()).then(|| deferred::CURSOR.to_owned()),
        ),
        Some(c) if c == deferred::CURSOR => (&core.deferred, None),
        Some(c) => {
            return Err(ErrorData::invalid_params(
                format!("unknown cursor {c:?}"),
                None,
            ));
        }
    };
    Ok(ListToolsResult {
        tools: defs.iter().map(|t| t.to_tool()).collect(),
        next_cursor: next,
        ..Default::default()
    })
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
        request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<ListToolsResult, ErrorData>> + MaybeSendFuture + '_ {
        let cursor = request.and_then(|r| r.cursor);
        std::future::ready(list_page(&self.core, cursor.as_deref()))
    }

    fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<CallToolResponse, ErrorData>> + MaybeSendFuture + '_ {
        let who = ident_of(&self.core.cfg.default_actor, &context.extensions);
        let core = self.core.clone();
        async move {
            if !core.knows(&request.name) {
                return Err(ErrorData::invalid_params(
                    format!("unknown tool {}", request.name),
                    None,
                ));
            }
            let r = tokio::task::spawn_blocking(move || {
                core.call(&request.name, request.arguments, &who)
            })
            .await
            .map_err(|e| ErrorData::internal_error(format!("tool task failed: {e}"), None))?;
            Ok(CallToolResponse::Complete(r))
        }
    }

    fn get_tool(&self, name: &str) -> Option<rmcp::model::Tool> {
        self.core.tool(name).map(|t| t.to_tool())
    }
}
