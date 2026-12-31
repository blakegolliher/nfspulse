//! The live terminal display.
//!
//! [`app`] holds the state and reacts to events and keys. The other modules
//! draw. [`screen`] decides what the terminal has room for and lays it
//! out: under the [`legend`] a [`panel`] for each endpoint, or the
//! [`compact_list`] when there are too many, or the [`help`], and at the
//! bottom the key [`hints`]. A panel is a frame with the endpoint's
//! [`endpoint_title`] and figures around a graph: the [`layer_graph`] of
//! medians, or the [`heatmap`] of every sample. A line of the list has the
//! same title and figures, and a [`sparkline`] for a graph. All graphs take
//! their scale from [`scale`] and their colors from [`theme`]. [`order`]
//! says which endpoint comes first.
//!
//! All of that is plain code that draws into a buffer, so it is tested
//! without a terminal. Only [`terminal`] touches the real one.

pub mod app;
pub mod compact_list;
pub mod endpoint_title;
pub mod heatmap;
pub mod help;
pub mod hints;
pub mod layer_graph;
pub mod legend;
pub mod order;
pub mod panel;
pub mod scale;
pub mod screen;
pub mod sparkline;
pub mod terminal;
pub mod theme;
