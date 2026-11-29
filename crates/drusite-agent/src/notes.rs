// SPDX-License-Identifier: AGPL-3.0-or-later

//! The documents the MCP tools work on here: one store per workspace this agent device was
//! given, each kept in sync like any device's. The tools are `drusite-mcp`'s own, with the same
//! policy as everywhere (no delete tools, journal read-only unless allowed, every change recorded
//! and undoable); each workspace's calls go to its store, through the desktop's local `Notes`.

use std::collections::BTreeMap;

use drusite_core::agents::local::LocalNotes;
use drusite_crdt::{Page, Workspace};
use drusite_mcp::{
    Activity, Agent, Change, Hit, Notes, ShareRequest, ToolError, ToolResult, WorkspaceInfo,
};
use drusite_model::{PageId, WorkspaceId};

#[derive(Debug, Clone)]
pub(crate) struct AgentNotes {
    pub(crate) stores: BTreeMap<WorkspaceId, LocalNotes>,
    /// Its person let it edit (up to their own role, which the server checks too).
    pub(crate) write: bool,
}

impl AgentNotes {
    fn store(&self, ws: WorkspaceId) -> ToolResult<&LocalNotes> {
        self.stores
            .get(&ws)
            .ok_or_else(|| ToolError::NotFound("no such workspace".to_owned()))
    }
}

impl Notes for AgentNotes {
    async fn workspaces(&self, _agent: &Agent) -> ToolResult<Vec<WorkspaceInfo>> {
        Ok(self
            .stores
            .keys()
            .map(|id| WorkspaceInfo {
                id: *id,
                writable: self.write,
                elsewhere: None,
            })
            .collect())
    }

    async fn workspace(&self, agent: &Agent, ws: WorkspaceId) -> ToolResult<Workspace> {
        self.store(ws)?.workspace(agent, ws).await
    }

    async fn find_page(&self, agent: &Agent, page: PageId) -> ToolResult<Option<WorkspaceId>> {
        for notes in self.stores.values() {
            if let Some(ws) = notes.find_page(agent, page).await? {
                return Ok(Some(ws));
            }
        }
        Ok(None)
    }

    async fn page(&self, agent: &Agent, ws: WorkspaceId, page: PageId) -> ToolResult<Page> {
        self.store(ws)?.page(agent, ws, page).await
    }

    async fn search(
        &self,
        agent: &Agent,
        ws: WorkspaceId,
        query: &str,
        limit: usize,
    ) -> ToolResult<Vec<Hit>> {
        self.store(ws)?.search(agent, ws, query, limit).await
    }

    async fn share(
        &self,
        _agent: &Agent,
        _ws: WorkspaceId,
        _page: PageId,
        _request: ShareRequest,
    ) -> ToolResult<String> {
        Err(ToolError::Forbidden(
            "an agent device can't publish pages: publishing makes a readable copy, which only \
             the person's own devices make"
                .to_owned(),
        ))
    }

    async fn commit(
        &self,
        agent: &Agent,
        ws: WorkspaceId,
        change: Change,
        activity: Activity,
    ) -> ToolResult<()> {
        if !self.write {
            return Err(ToolError::Forbidden(
                "this agent device may only read".to_owned(),
            ));
        }
        self.store(ws)?.commit(agent, ws, change, activity).await
    }
}
