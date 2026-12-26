// SPDX-License-Identifier: AGPL-3.0-or-later

//! The Drusite server: one binary with its modules inside. It needs PostgreSQL 16+ with
//! pgvector, and any S3-compatible store; nothing else.

pub mod access;
pub mod account;
pub mod account_deletion;
pub mod agent_tokens;
pub mod ai;
pub mod analytics;
pub mod app;
pub mod ask;
pub mod attachments;
pub mod auth;
pub mod calendars;
pub mod cli;
pub mod config;
pub mod config_reference;
pub mod conversion;
pub mod crypto;
pub mod db;
pub mod e2ee;
mod e2ee_moves;
pub mod files;
pub mod fonts;
pub mod groups;
pub mod health;
pub mod keys;
pub mod mcp;
pub mod meetings;
pub mod members;
pub mod policy;
pub mod publish;
pub mod search;
pub mod share_groups;
pub mod storage;
pub mod sync;
pub mod telemetry;
pub mod web;
