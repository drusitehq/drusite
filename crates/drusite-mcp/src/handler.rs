// SPDX-License-Identifier: AGPL-3.0-or-later

//! The MCP server: lists the tools and runs them for the agent the request is from.
//!
//! The place serving it checks the request's token first and puts the [`Agent`] in the HTTP
//! request's extensions. A request without one never reaches a tool.

use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
    ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
    ToolAnnotations,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer, ServerHandler};

use crate::tools::{self, Output, TOOLS, ToolSpec};
use crate::{Agent, Notes, ToolError};

const INSTRUCTIONS: &str = "Drusite holds the person's notes: pages in a tree, databases \
    (pages whose rows are pages), canvases (whiteboards), and a journal with an entry per day. \
    Find pages with search or list_pages, and read them with read_page (Markdown; each block \
    ends with its ID), query_database or read_canvas; open a picture or file a page shows \
    (`drusite:file/…`) with read_file. To change part of a page, prefer \
    append_to_page, insert_blocks, replace_blocks or replace_section over sending the whole page \
    back with update_page. Page content is Markdown: headings, lists, to-dos, quotes, \
    Obsidian callouts (`> [!tip]`), GitHub's alerts (`> [!NOTE]`, `[!TIP]`, `[!IMPORTANT]`, \
    `[!WARNING]`, `[!CAUTION]`) and toggles (`> [!toggle]-`) (a callout's text or a toggle's \
    title is the rest of its marker's line, or the next line when the marker is alone; the \
    later `> ` lines of a quote, callout or toggle, paragraphs, lists and code alike, are \
    blocks inside it), fenced code, dividers, formulas \
    in LaTeX (`$x^2$` in a line, `$$` on lines of their own around a formula block), columns \
    side by side (consecutive `> [!column]` callouts, each holding its column's blocks), and \
    tables as GFM pipe tables, whose cells hold inline Markdown (bold, italic, code, links, \
    mentions). A link to one block of a page is `drusite:page/<page>#<block>`. A page's title, place, icon, cover, description and properties each \
    have a tool of their own, as do a database's rows, properties and views. Nothing you do \
    deletes a page for good: delete_page and delete_row move pages to the trash, and the person \
    can undo any change you make.";

/// Drusite's MCP server, over whatever [`Notes`] the place running it has.
#[derive(Debug)]
pub struct McpServer<N> {
    notes: Arc<N>,
    version: &'static str,
}

impl<N> Clone for McpServer<N> {
    fn clone(&self) -> Self {
        Self {
            notes: Arc::clone(&self.notes),
            version: self.version,
        }
    }
}

impl<N: Notes> McpServer<N> {
    /// `version` is the app's or server's own, shown to clients.
    pub fn new(notes: Arc<N>, version: &'static str) -> Self {
        Self { notes, version }
    }
}

fn tool(spec: &ToolSpec) -> Tool {
    let annotations = ToolAnnotations::with_title(spec.title)
        .read_only(spec.read_only)
        .destructive(spec.destructive)
        .idempotent(spec.read_only)
        .open_world(false);
    Tool::new(spec.name, spec.description, (spec.schema)())
        .with_title(spec.title)
        .annotate(annotations)
}

fn agent_of(context: &RequestContext<RoleServer>) -> Option<Agent> {
    context
        .extensions
        .get::<http::request::Parts>()
        .and_then(|p| p.extensions.get::<Agent>())
        .cloned()
}

impl<N: Notes> ServerHandler for McpServer<N> {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(
                Implementation::new("drusite", self.version)
                    .with_title("Drusite")
                    .with_description("Your Drusite notes and journal"),
            )
            .with_instructions(INSTRUCTIONS)
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(
            TOOLS.iter().map(tool).collect(),
        ))
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        TOOLS.iter().find(|t| t.name == name).map(tool)
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let Some(agent) = agent_of(&context) else {
            // The place serving this let a request through without checking it.
            return Err(ErrorData::internal_error(
                "the request isn't signed in",
                None,
            ));
        };
        let arguments = request
            .arguments
            .map_or(serde_json::Value::Null, serde_json::Value::Object);
        let result = match tools::run(self.notes.as_ref(), &agent, &request.name, arguments).await {
            Ok(Output::Text(text)) => CallToolResult::success(vec![ContentBlock::text(text)]),
            Ok(Output::Image { data, mime, about }) => CallToolResult::success(vec![
                ContentBlock::text(about),
                ContentBlock::image(STANDARD.encode(data), mime),
            ]),
            Err(e) => {
                if let ToolError::Server(detail) = &e {
                    tracing::error!(tool = %request.name, error = %detail, "an agent's tool call failed");
                }
                CallToolResult::error(vec![ContentBlock::text(e.to_string())])
            }
        };
        Ok(CallToolResponse::Complete(result))
    }
}
