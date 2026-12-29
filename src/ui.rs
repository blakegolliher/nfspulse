//! The live terminal display.
//!
//! [`app`] holds the state and reacts to events and keys. The other modules
//! draw: [`screen`] lays out the whole display, [`panel`] draws one
//! endpoint, and [`layer_graph`] draws its graph, with the scale from
//! [`axis`] and the colors from [`theme`]. All of that is plain code that
//! draws into a buffer, so it is tested without a terminal. Only
//! [`terminal`] touches the real one.

pub mod app;
pub mod axis;
pub mod layer_graph;
pub mod panel;
pub mod screen;
pub mod terminal;
pub mod theme;
