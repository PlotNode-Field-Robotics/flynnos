//! The rmcp handler: lists the catalog and hands calls to [`Core`].

use crate::core::{Core, Ident, RemoteIdentity};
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

/// Identity: the grant's, when the remote auth layer put one on the
/// request (headers are then ignored); else HTTP headers (self-asserted,
/// never a reserved `remote-` name); else the configured default.
pub fn ident_of(default: &Option<Actor>, ext: &rmcp::model::Extensions) -> Ident {
    if let Some(parts) = ext.get::<http::request::Parts>() {
        if let Some(r) = parts.extensions.get::<RemoteIdentity>() {
            return Ident {
                actor: Some(Actor {
                    agent: r.agent.clone(),
                    session: r.session.clone(),
                }),
                scopes: Some(r.scopes.clone()),
            };
        }
        let h = |n: &str| {
            parts
                .headers
                .get(n)
                .and_then(|v| v.to_str().ok())
                .and_then(clean)
        };
        return match h("x-flynnos-agent").filter(|a| {
            !flynnos_auth::client::is_remote_name(a) && !flynnos_auth::client::is_human_name(a)
        }) {
            Some(agent) => Ident {
                actor: Some(Actor {
                    agent,
                    session: h("x-flynnos-session").unwrap_or_else(|| "http".into()),
                }),
                scopes: None,
            },
            None => Ident::local(None),
        };
    }
    Ident::local(default.clone())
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
        context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<ListToolsResult, ErrorData>> + MaybeSendFuture + '_ {
        // a remote caller sees only the tools its scopes allow, so it never
        // tries one it cannot use (no step-up loop)
        let who = ident_of(&self.core.cfg.default_actor, &context.extensions);
        let tools = self
            .core
            .catalog
            .iter()
            .filter(|t| who.may_use(t))
            .map(|t| t.to_tool())
            .collect();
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
            .map_err(|_| {
                ErrorData::internal_error("the tool call failed inside the server", None)
            })?;
            Ok(CallToolResponse::Complete(r))
        }
    }

    /// rmcp calls this only to check `Mcp-Param-*` headers against a tool's
    /// input schema (SEP-2243), with no request and so no caller identity:
    /// it cannot follow a remote caller's scopes. It gives away nothing the
    /// public catalog does not, and every call is still checked against the
    /// scopes in the core (`tools/list` is filtered per caller).
    fn get_tool(&self, name: &str) -> Option<rmcp::model::Tool> {
        self.core
            .catalog
            .iter()
            .find(|t| t.name == name)
            .map(|t| t.to_tool())
    }
}
