//! The rmcp handler: lists the catalog and hands calls to [`Core`].

use crate::core::{Core, Door, Ident, RemoteIdentity};
use flynnos_items::model::Actor;
use rmcp::{
    ServerHandler,
    model::{
        CallToolRequestParams, CallToolResponse, ErrorData, GetPromptRequestParams,
        GetPromptResponse, GetPromptResult, GetSkillRequestParams, GetSkillResult,
        ListPromptsResult, ListResourceTemplatesResult, ListResourcesResult, ListSkillsResult,
        ListToolsResult, MetaObject, PaginatedRequestParams, ReadResourceRequestParams,
        ReadResourceResponse, ReadResourceResult, ResourceContents, ResourceTemplate,
        ServerCapabilities, ServerConfig, Skill, SkillFrontmatter, SkillResource, SkillResources,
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
    ident_in(default, Door::Local, ext)
}

/// [`ident_of`] for a core whose stdio-style clients came in by `door`
/// (HTTP requests are `Http`, remote grants `Remote`, whatever it says).
pub fn ident_in(default: &Option<Actor>, door: Door, ext: &rmcp::model::Extensions) -> Ident {
    if let Some(parts) = ext.get::<http::request::Parts>() {
        if let Some(r) = parts.extensions.get::<RemoteIdentity>() {
            return Ident {
                actor: Some(Actor {
                    agent: r.agent.clone(),
                    session: r.session.clone(),
                }),
                door: Door::Remote,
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
                door: Door::Http,
                scopes: None,
            },
            None => Ident {
                door: Door::Http,
                ..Ident::local(None)
            },
        };
    }
    Ident {
        door,
        ..Ident::local(default.clone())
    }
}

/// A served procedure as the skills extension's entry: `SKILL.md`'s URI,
/// its front matter, and every file with its `sha256:` digest and size.
/// `_meta` carries the FlynnOS digest, version and record, so a client can
/// pin the version with `get @skill/<name>@<digest>`.
/// `serverInfo.version`: the crate version and, in an ARCADE build (which sets
/// `FLYNNOS_BUILD_SHA`), the commit as semver build metadata, so two releases
/// can be told apart.
fn server_version(sha: Option<&str>) -> String {
    let version = env!("CARGO_PKG_VERSION");
    match sha.filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_hexdigit())) {
        Some(sha) => format!("{version}+{sha}"),
        None => version.into(),
    }
}

fn to_skill(e: &crate::skills::SkillEntry) -> Skill {
    use crate::skills::skill_uri;
    let files = e
        .files
        .iter()
        .map(|f| {
            SkillResource::new(
                skill_uri(&e.name, &f.path),
                format!("sha256:{}", f.sha256),
                f.size,
            )
        })
        .collect();
    let mut meta = serde_json::Map::new();
    meta.insert("io.flynnos/digest".into(), e.digest.clone().into());
    meta.insert("io.flynnos/version".into(), e.version.into());
    meta.insert("io.flynnos/record".into(), e.record.clone().into());
    Skill::new(
        skill_uri(&e.name, crate::skills::SKILL_FILE_NAME),
        SkillFrontmatter::new(e.name.clone(), e.description.clone()),
        SkillResources::Files(files),
    )
    .with_meta(MetaObject(meta))
}

impl<S> ServerHandler for FlynnServer<S>
where
    S: disc::Store + Send + 'static,
    S::Error: std::fmt::Debug,
{
    fn get_info(&self) -> ServerConfig {
        let mut info = ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                // FT-178: the orient prompt (read-only, nothing written)
                .enable_prompts()
                // SEP-2640 (FT-171): skills/list per key, skills/get by URI
                .enable_skills()
                .build(),
        );
        info.server_info.name = "flynnos-mcp".into();
        info.server_info.version = server_version(option_env!("FLYNNOS_BUILD_SHA"));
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
        let who = ident_in(
            &self.core.cfg.default_actor,
            self.core.door,
            &context.extensions,
        );
        // MCP Apps (FT-209): the cockpit's link rides on `brief` only for a
        // client that declares the extension
        let apps = crate::apps::declares_apps(context.client_capabilities().as_ref());
        let tools = self
            .core
            .catalog
            .iter()
            .filter(|t| who.may_use(t))
            // a narrow door lists only what it lets through
            .filter(|t| {
                self.core
                    .door_allow
                    .as_ref()
                    .is_none_or(|a| a.lists(t.name))
            })
            .map(|t| {
                let tool = t.to_tool();
                if apps && t.name == crate::apps::LINKED_TOOL {
                    crate::apps::link(tool)
                } else {
                    tool
                }
            })
            .collect();
        std::future::ready(Ok(ListToolsResult {
            tools,
            ..Default::default()
        }))
    }

    fn call_tool(
        &self,
        mut request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<CallToolResponse, ErrorData>> + MaybeSendFuture + '_ {
        let who = ident_in(
            &self.core.cfg.default_actor,
            self.core.door,
            &context.extensions,
        );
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
            // a handler that has a small question for Flynn (FT-207) reaches
            // the client through this, by whichever way the revision allows
            let form = crate::forms::ctx_for(
                &context,
                request.input_responses.take(),
                tokio::runtime::Handle::current(),
            );
            let (r, pending) = tokio::task::spawn_blocking(move || {
                let _flight = flight;
                crate::forms::run_with(form, || {
                    core.call_with(&request.name, request.arguments, &who, &meta)
                })
            })
            .await
            .map_err(|_| {
                ErrorData::internal_error(
                    "the tool call failed inside the server, often because it is at its own limit; wait a minute, read what you meant to change, and retry a write with the same idempotency_key",
                    None,
                )
            })?;
            // 2026-07-28: the form travels in the result; the retry brings the answer
            if let Some(ask) = pending.as_ref().and_then(crate::forms::input_required) {
                return Ok(CallToolResponse::InputRequired(ask));
            }
            Ok(CallToolResponse::Complete(r))
        }
    }

    /// `skills/list` (FT-171): the listed procedures (the same for every
    /// key, F-074), each with its manifest (sha256 and size per
    /// file, which the client checks).
    fn list_skills(
        &self,
        _request: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<ListSkillsResult, ErrorData>> + MaybeSendFuture + '_ {
        let who = ident_in(
            &self.core.cfg.default_actor,
            self.core.door,
            &context.extensions,
        );
        let core = self.core.clone();
        async move {
            let list = tokio::task::spawn_blocking(move || core.skills_list(&who))
                .await
                .map_err(|_| {
                    ErrorData::internal_error("the list failed inside the server", None)
                })?;
            Ok(ListSkillsResult::with_all_items(
                list.iter().map(to_skill).collect(),
            ))
        }
    }

    /// `skills/get`: any current procedure by the URI of its `SKILL.md`,
    /// listed or not (runbooks load here).
    fn get_skill(
        &self,
        request: GetSkillRequestParams,
        context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<GetSkillResult, ErrorData>> + MaybeSendFuture + '_ {
        let who = ident_in(
            &self.core.cfg.default_actor,
            self.core.door,
            &context.extensions,
        );
        let core = self.core.clone();
        async move {
            let uri = request.uri;
            let name = match crate::skills::parse_skill_uri(&uri) {
                Some((n, crate::skills::SKILL_FILE_NAME)) => n.to_owned(),
                _ => {
                    return Err(ErrorData::invalid_params(
                        "not a skill URI: skill://<name>/SKILL.md",
                        Some(serde_json::json!({"uri": uri})),
                    ));
                }
            };
            let r = tokio::task::spawn_blocking(move || core.skills_get(&name, &who))
                .await
                .map_err(|_| {
                    ErrorData::internal_error("the read failed inside the server", None)
                })?;
            match r {
                Ok(e) => Ok(GetSkillResult::new(to_skill(&e))),
                Err(crate::skills::SkillMiss::NotPermitted) => Err(ErrorData::invalid_request(
                    "this connection's grant does not include read",
                    None,
                )),
                Err(crate::skills::SkillMiss::NotServed(why)) => Err(ErrorData::invalid_params(
                    format!("no skill is served at {uri}: {why}"),
                    Some(serde_json::json!({"uri": uri})),
                )),
            }
        }
    }

    /// `prompts/list` (FT-178): the one prompt, `orient`.
    fn list_prompts(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<ListPromptsResult, ErrorData>> + MaybeSendFuture + '_ {
        std::future::ready(Ok(ListPromptsResult {
            prompts: crate::wake::prompts(),
            ..Default::default()
        }))
    }

    /// `prompts/get orient`: the text that tells the model to call `brief`
    /// and reconcile retractions. It reads nothing and writes nothing.
    fn get_prompt(
        &self,
        request: GetPromptRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<GetPromptResponse, ErrorData>> + MaybeSendFuture + '_ {
        std::future::ready(if request.name != crate::wake::ORIENT_PROMPT {
            Err(ErrorData::invalid_params(
                format!("no prompt named {}", request.name),
                Some(serde_json::json!({"prompts": [crate::wake::ORIENT_PROMPT]})),
            ))
        } else {
            let focus = request
                .arguments
                .as_ref()
                .and_then(|a| a.get("focus"))
                .and_then(|v| v.as_str());
            match crate::wake::orient_prompt(focus) {
                Some(m) => Ok(GetPromptResult::new(m)
                    .with_description("Orient against FlynnOS")
                    .into()),
                None => Err(ErrorData::internal_error("no prompt text", None)),
            }
        })
    }

    /// `resources/list` (FT-178): the card, the current rules and the syntax
    /// guide, plus the cockpit view (FT-209) for a client that declares MCP
    /// Apps and whose door lets `brief` through. Stored files stay a
    /// template, never listed one by one.
    fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<ListResourcesResult, ErrorData>> + MaybeSendFuture + '_ {
        let shown = crate::apps::declares_apps(context.client_capabilities().as_ref())
            && self
                .core
                .door_allow
                .as_ref()
                .is_none_or(|a| a.lists(crate::apps::LINKED_TOOL));
        let mut resources = crate::wake::resources();
        if shown {
            resources.push(crate::apps::resource());
        }
        std::future::ready(Ok(ListResourcesResult {
            resources,
            ..Default::default()
        }))
    }

    /// One template: the stored files (`flynn://blob/sha256:<hex>`, the
    /// `resource_link`s `get` returns). Nothing is listed one by one.
    fn list_resource_templates(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<ListResourceTemplatesResult, ErrorData>> + MaybeSendFuture + '_
    {
        let mut t = ResourceTemplate::new("flynn://blob/sha256:{hash}", "blob");
        t.title = Some("A stored file".into());
        t.description = Some(
            "The bytes of a file uploaded to FlynnOS, by its SHA-256 (the resource_link on an attachment row of get)."
                .into(),
        );
        let mut v = ResourceTemplate::new(crate::view::PAGE_TEMPLATE, "view-page");
        v.title = Some("A page of a stored file, as a picture".into());
        v.description = Some(
            "Page N of a stored PDF or image as a PNG, width pixels wide (rounded up to 64, at most 2048), made in the jailed preview worker (get @view/sha256:<hex> says how many pages)."
                .into(),
        );
        v.mime_type = Some("image/png".into());
        std::future::ready(Ok(ListResourceTemplatesResult {
            resource_templates: vec![t, v],
            ..Default::default()
        }))
    }

    /// `flynn://blob/sha256:<hex>`: the stored bytes, base64, only for a blob
    /// this ledger recorded, with the read scope, up to 8 MiB.
    fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<ReadResourceResponse, ErrorData>> + MaybeSendFuture + '_ {
        use crate::blobs::ReadErr;
        let who = ident_in(
            &self.core.cfg.default_actor,
            self.core.door,
            &context.extensions,
        );
        let core = self.core.clone();
        async move {
            let uri = request.uri.clone();
            // the cockpit view: static text, no ledger data; it needs `brief`
            // on a narrow door, like the card
            if uri.starts_with(crate::apps::UI_SCHEME) {
                if let Err(e) = core.door_read(crate::gate::CARD_URI, &who) {
                    return Err(ErrorData::invalid_request(e, None));
                }
                return if crate::apps::is_cockpit(&uri) {
                    let portal = core.brief_cfg.portal_origin.clone();
                    Ok(
                        ReadResourceResult::new(vec![crate::apps::read(&uri, portal.as_deref())])
                            .into(),
                    )
                } else {
                    Err(ErrorData::resource_not_found(
                        "no such resource",
                        Some(serde_json::json!({"uri": uri})),
                    ))
                };
            }
            // a narrow door reads what its tools read (FT-452)
            if let Err(e) = core.door_read(&uri, &who) {
                return Err(ErrorData::invalid_request(e, None));
            }
            let r = tokio::task::spawn_blocking(move || {
                if request.uri.starts_with(crate::gate::CARD_URI) {
                    core.read_card(&request.uri, &who)
                        .map(|t| ("application/json".to_owned(), t.into_bytes()))
                } else if request.uri == crate::wake::RULES_URI {
                    core.read_rules(&who)
                        .map(|t| ("application/json".to_owned(), t.into_bytes()))
                } else if request.uri == crate::wake::GUIDE_URI {
                    Ok((
                        "text/plain".to_owned(),
                        crate::wake::SYNTAX_GUIDE.as_bytes().to_vec(),
                    ))
                } else if request.uri.starts_with(crate::skills::SKILL_SCHEME) {
                    core.read_skill_file(&request.uri, &who)
                } else if request.uri.starts_with("flynn://view/") {
                    core.read_view_page(&request.uri, &who)
                } else {
                    core.read_blob(&request.uri, &who)
                }
            })
            .await
            .map_err(|_| ErrorData::internal_error("the read failed inside the server", None))?;
            match r {
                Ok((mime, bytes)) if crate::wake::is_wake_uri(&uri) => {
                    let text = String::from_utf8(bytes).unwrap_or_default();
                    Ok(ReadResourceResult::new(vec![
                        ResourceContents::text(text, uri).with_mime_type(mime),
                    ])
                    .into())
                }
                Ok((mime, bytes)) if uri.starts_with(crate::skills::SKILL_SCHEME) => {
                    // checked UTF-8 text when it was served
                    let text = String::from_utf8(bytes)
                        .map_err(|_| ErrorData::internal_error("a skill file is not text", None))?;
                    Ok(ReadResourceResult::new(vec![
                        ResourceContents::text(text, uri).with_mime_type(mime),
                    ])
                    .into())
                }
                Ok((mime, bytes)) => {
                    Ok(
                        ReadResourceResult::new(vec![ResourceContents::BlobResourceContents {
                            uri,
                            mime_type: Some(mime),
                            blob: crate::blobs::base64_encode(&bytes),
                            meta: None,
                        }])
                        .into(),
                    )
                }
                Err(ReadErr::NotFound) => Err(ErrorData::resource_not_found(
                    "no such resource",
                    Some(serde_json::json!({"uri": uri})),
                )),
                Err(ReadErr::NotPermitted) => Err(ErrorData::invalid_request(
                    "this connection's grant does not include read",
                    None,
                )),
                Err(ReadErr::TooLarge(n)) => Err(ErrorData::invalid_request(
                    format!(
                        "the file is {n} bytes; resources/read returns at most {}",
                        crate::blobs::MAX_READ
                    ),
                    None,
                )),
                Err(ReadErr::Unavailable(m)) => Err(ErrorData::internal_error(m, None)),
            }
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

#[cfg(test)]
mod tests {
    use super::server_version;

    #[test]
    fn server_version_names_the_commit_of_a_release_build() {
        let v = env!("CARGO_PKG_VERSION");
        assert_eq!(server_version(Some("abc1234")), format!("{v}+abc1234"));
        assert_eq!(server_version(None), v);
        assert_eq!(server_version(Some("")), v);
        assert_eq!(server_version(Some("not a sha")), v);
    }
}
