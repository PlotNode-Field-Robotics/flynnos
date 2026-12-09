//! The jobs a preview worker runs (always built: the cache and the
//! validation key on them, with or without the worker feature).

/// One job of the worker. `Preview` is the attachment preview (WP-8b); the
/// others are the viewer's (F-024): a page at a width, or the whole text.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Job {
    #[default]
    Preview,
    /// Page `page` (from 1) scaled to `width` pixels (an image is page 1).
    Page { page: u32, width: u32 },
    /// The text: every page of a PDF, or an HTML file as sanitised
    /// Markdown (`format` is `html`).
    Text { format: String },
}

impl Job {
    /// The worker's arguments for this job.
    pub fn args(&self) -> Vec<String> {
        match self {
            Job::Preview => Vec::new(),
            Job::Page { page, width } => vec![
                "--job".into(),
                "page".into(),
                "--page".into(),
                page.to_string(),
                "--width".into(),
                width.to_string(),
            ],
            Job::Text { format } => {
                vec![
                    "--job".into(),
                    "text".into(),
                    "--format".into(),
                    format.clone(),
                ]
            }
        }
    }

    /// The job on the preview service's wire (`op: "job"`).
    pub fn to_json(&self) -> serde_json::Value {
        match self {
            Job::Preview => serde_json::json!({"kind": "preview"}),
            Job::Page { page, width } => {
                serde_json::json!({"kind": "page", "page": page, "width": width})
            }
            Job::Text { format } => serde_json::json!({"kind": "text", "format": format}),
        }
    }

    /// A job from the wire; `None` for anything not exactly one of these
    /// (page from 1, width up to [`MAX_WIDTH`], text format plain or html).
    pub fn from_json(v: &serde_json::Value) -> Option<Job> {
        let num = |k: &str| v[k].as_u64().and_then(|n| u32::try_from(n).ok());
        match v["kind"].as_str()? {
            "preview" => Some(Job::Preview),
            "page" => {
                let (page, width) = (num("page")?, num("width")?);
                (page >= 1 && (1..=MAX_WIDTH).contains(&width)).then_some(Job::Page { page, width })
            }
            "text" => match v["format"].as_str()? {
                f @ ("plain" | "html") => Some(Job::Text { format: f.into() }),
                _ => None,
            },
            _ => None,
        }
    }

    /// The part of the cache key that names the job.
    pub fn key(&self) -> String {
        match self {
            Job::Preview => "preview".into(),
            Job::Page { page, width } => format!("page:{page}:w{width}"),
            Job::Text { format } => format!("text:{format}"),
        }
    }
}

/// The widest page the viewer renders, in pixels.
pub const MAX_WIDTH: u32 = 2048;
/// The tallest page the viewer renders, in pixels.
pub const MAX_HEIGHT: u32 = 4096;
