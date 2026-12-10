//! Wire and file formats shared by the client.
//!
//! - [`wire`]: VarInts, length-prefixed strings and packet frames.
//! - [`nbt`]: named binary tags as Java writes them to files (`servers.dat`), with
//!   Java's modified UTF-8.
//! - [`text`]: text components, flattened into styled spans for drawing.
//! - [`status`]: the server list's status response.
//! - [`item`]: item stacks and their data components, as play packets carry them.
//! - [`hashed`]: the hashes of item stacks a container click carries.
//! - [`profile`]: profiles whose skin is shown.
//! - [`particle`]: particles and the packet that makes them.
//! - [`packets`]: the login and configuration packets, and those play shares with them.
//! - [`chunk`]: a chunk packet's sections, read into one value per block.
//! - [`commands`]: the server's command graph.
//! - [`dialog`]: the dialogs servers show, server links, and the custom click action.
//! - [`map`]: maps' colours and decorations as the server sends them.

#![forbid(unsafe_code)]

pub mod advancement;
pub mod chunk;
pub mod commands;
pub mod dialog;
pub mod hashed;
pub mod item;
pub mod map;
pub mod nbt;
pub mod packets;
pub mod particle;
pub mod profile;
pub mod recipe;
pub mod snbt;
pub mod status;
pub mod text;
pub mod trade;
pub mod wire;
