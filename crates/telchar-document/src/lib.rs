//! PDF document structure (ISO 32000-2:2020 7.7), content streams (7.8) and
//! the graphics operators of clause 8.
//!
//! ```
//! use telchar_document::{Document, DocumentBuilder, FillRule, PageBuilder, Rect};
//!
//! let mut doc = DocumentBuilder::new();
//! let mut page = PageBuilder::new(Rect::a4());
//! page.content().fill_rgb(0.9, 0.2, 0.1).rect(72.0, 72.0, 200.0, 100.0).fill(FillRule::NonZero);
//! doc.add_page(page).unwrap();
//! let bytes = doc.finish().unwrap();
//!
//! let read = Document::open(&bytes).unwrap();
//! assert_eq!(read.pages().unwrap().len(), 1);
//! assert!(read.check().is_empty());
//! ```
#![forbid(unsafe_code)]

pub mod attributes;
pub mod builder;
pub mod content;
pub mod decode;
pub mod geometry;
pub mod graphics;
pub mod image;
pub mod marked;
pub mod metadata;
pub mod navigation;
pub mod reader;
pub mod standard;
pub mod structure;
mod structure_rules;
pub mod tags;
pub mod text;
pub mod wtpdf;

pub use attributes::{Attributes, Layout, ListNumbering, NoteType, Placement, Scope, TableAttributes, TextAlign};
pub use builder::{DocumentBuilder, PAGE_TREE_FANOUT, PageBuilder, ResourceKind, Resources};
pub use content::{ContentBuilder, FillRule, LineCap, LineJoin, Operation, check_nesting, parse_content};
pub use telchar_file::XrefMode;
pub use geometry::{Matrix, Rect, mm};
pub use graphics::{BlendMode, DeviceColorSpace, ExtGState, FormBuilder, Function, RenderingIntent, Shading};
pub use image::ImageSource;
pub use marked::{Artifact, ArtifactSubtype, ArtifactType, Edge, SpanProperties};
pub use metadata::Metadata;
pub use navigation::{Destination, LabelStyle, Link, OutlineItem, PageLabel, Target, View};
pub use reader::{Document, LinkEntry, OutlineEntry, PageInfo};
pub use standard::StandardType;
pub use structure::{Element, ElementId, ElementType, NamespaceId};
pub use tags::{StructureElement, StructureKid, StructureTree};
pub use text::{FontId, ShapedText, TextRenderingMode};
pub use wtpdf::WtpdfLevel;
