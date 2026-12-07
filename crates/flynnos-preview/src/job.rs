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
