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

pub mod action;
pub mod action_reader;
pub mod annotation;
mod annotation_check;
pub mod annotation_path;
pub mod annotation_reader;
mod annotation_redraw;
mod annotation_shapes;
mod annotation_writer;
mod appearance;
pub mod artwork;
pub mod assembly;
mod assembly_structure;
pub mod attachment;
pub mod attestation;
mod attribute_rules;
pub mod attributes;
pub mod builder;
pub mod button;
pub mod calculator;
mod catalog_check;
mod cmap;
pub mod collection;
pub mod collection_reader;
pub mod color;
mod color_glyph;
pub mod color_reader;
pub mod content;
mod content_use;
pub mod conversion;
#[doc(hidden)]
pub mod coverage;
pub mod decode;
pub mod drawing;
mod east_asian;
pub mod editor;
mod external;
pub mod fdf;
pub mod fdf_exchange;
mod field_font;
pub mod fields;
mod font_check;
mod font_embed;
mod font_program;
mod font_subset;
pub mod form;
mod form_check;
pub mod form_reader;
mod form_writer;
pub mod function;
pub mod geometry;
pub mod geospatial;
mod glyph_font;
pub mod graphics;
mod graphics_check;
mod grid;
pub mod halftone;
pub mod icc;
#[doc(hidden)]
pub mod icc_transform;
pub mod image;
mod image_check;
mod image_color;
pub mod image_effect;
mod inline_image;
pub mod invoice;
mod jpeg2000;
pub mod language;
mod lighting;
pub mod marked;
pub mod measure;
pub mod measure_reader;
pub mod media;
pub mod metadata;
pub mod metadata_reader;
mod modification;
pub mod multimedia;
mod multimedia_check;
pub mod names;
pub mod navigation;
pub mod optimize;
pub mod optional;
pub mod output_intent;
pub mod page_piece;
pub mod page_text;
pub mod part;
pub mod pattern;
pub mod pdfa;
mod pdfa_content;
mod pdfa_convert;
mod pdfa_repair;
mod pdfa_syntax;
pub mod pdfua;
mod pdfua1;
mod pdfua1_content;
mod pdfua1_structure;
pub mod pdfx;
mod pdfx_content;
pub mod presentation;
pub mod presentation_check;
pub mod production;
pub mod reader;
mod redact_content;
mod redact_image;
mod redact_path;
pub mod redaction;
pub mod reference;
pub mod requirement;
mod rewrite;
mod rich_layout;
pub mod rich_media;
pub mod rich_text;
pub mod seed_value;
pub mod shading;
mod shading_reader;
pub mod shadow;
pub mod signature;
mod simple_font;
pub mod standard;
mod standard_fonts;
pub mod structure;
mod structure_rules;
pub mod svg;
mod swiss_payment;
mod tagged_form;
mod tagging;
pub mod tags;
pub mod template;
pub mod text;
pub mod text_effect;
pub mod transparency;
pub mod type3;
mod type3_check;
pub mod verify;
pub mod view3d;
pub mod wtpdf;
mod wtpdf_table;
pub mod xfdf;
mod xfdf_annotation;
mod xfdf_object;
mod xml;
pub mod xmp;
mod xmp_schema;

pub use action::{
    Action, DocumentEvent, EcmaScript, EmbeddedStep, FieldEvent, HideTarget, LayerChange, NamedAction, PageEvent,
    RemoteArticle, RemoteDestination, ScriptId, WidgetEvent,
};
pub use action_reader::{ActionInfo, ActionPlace};
pub use annotation::{
    Annotation, AnnotationBlend, AnnotationBorder, AnnotationId, AnnotationKind, AnnotationState, Appearances, Callout,
    Caption, CurveKind, CurvedShape, FixedPrint, FreeText, Leaders, LineEnding, LineShape, NoteIcon, Overlay, Point,
    Popup, Quad, Reply, Stamp, StampName, TextMarkup,
};
pub use annotation_path::{CurvedPath, PathStep};
pub use annotation_reader::{AnnotationInfo, Annotator};
pub use appearance::{BorderStyle, DeviceColor, Mark};
pub use artwork::{
    ActivateWhen, ActivePresentation, Animation, AnimationStyle, Artwork3D, ArtworkActivation, ArtworkAnnotation,
    ArtworkFormat, ArtworkId, ArtworkSource, ArtworkStatus, CommentedView, DeactivateWhen, Measurement3D,
    MeasurementId, MeasurementKind, PresentationWindow, SharedArtworkId, UnitScale, Units3D, WindowAlignment,
    WindowExtent,
};
pub use assembly::{Assembled, AssemblyOptions, DocumentAssembly, PageSelection};
pub use attachment::{AttachedFile, AttachmentIcon, FileAttachment, FileEntry, FileId, Relationship};
pub use attestation::{LegalAttestation, LegalContent};
pub use attributes::{
    Attributes, BlockAlign, EdgeStyle, Edges, Extent, GlyphOrientation, InlineAlign, Layout, LayoutColor, LineHeight,
    ListNumbering, NoteType, Placement, PrintRole, PrintState, RubyAlign, RubyPosition, Scope, TableAttributes,
    TextAlign, TextDecoration, TextPosition, UserProperty, WritingMode,
};
pub use builder::{DocumentBuilder, PAGE_TREE_FANOUT, PageBuilder, ResourceKind, Resources};
pub use button::{ButtonFace, ButtonLook, CaptionPosition, IconFit, IconScaling, WidgetLook};
pub use calculator::Calculator;
pub use collection::{
    Collection, CollectionColors, CollectionField, CollectionFieldKind, CollectionItem, CollectionLayout,
    CollectionSplit, CollectionValue, CollectionView, EncryptedPayload, Folder, FolderId,
};
pub use collection_reader::{CollectionFile, CollectionInfo, FolderInfo, PayloadInfo};
pub use color::{
    ColorSpace, DeviceN, DeviceNAttributes, EmbeddedColorSpace, MixingHints, NamedColorSpace, WHITE_D50, WHITE_D65,
};
pub use color_glyph::ColorCode;
pub use content::{
    ContentBuilder, FillRule, LineCap, LineJoin, Operation, check_mark_nesting, check_nesting, parse_content,
    parse_damaged_content,
};
pub use conversion::{ConversionOptions, InkConverter};
pub use drawing::{DecodedImage, DecodedMask, DrawnFont, DrawnGlyph};
pub use editor::{DocumentEditor, StampOptions};
pub use fdf::{Fdf, FdfAnnotation, FdfAppearance, FdfField, FdfPage, FdfScripts, FdfTemplate, FdfValue, FlagChange};
pub use fdf_exchange::{FdfReport, ImportedAnnotations};
pub use field_font::FieldFont;
pub use fields::{FormField, LockedFields};
pub use form::{
    Alignment, CheckBox, ChoiceField, ChoiceKind, ChoiceOption, Field, FieldId, FieldKind, FieldSelection, Highlight,
    PushButton, RadioButtons, SubmitCharset, SubmitFormat, SubmitOptions, TextField, TextStyle, Widget,
};
pub use form_reader::{FieldInfo, FieldType, FieldValue, Form, FormFiller};
pub use function::{Function, Sampled};
pub use geometry::{Matrix, Rect, mm};
pub use geospatial::{
    AngleUnit, AreaUnit, CoordinateSystem, GeoMeasure, GeoMeasure3D, GeoPoint, GeoPoint3D, LengthUnit, PointData,
    PointValue,
};
pub use glyph_font::GlyphDescriptions;
pub use graphics::{BlendMode, ExtGState, FormBuilder, RenderingIntent};
pub use halftone::{
    CurrentHalftone, Halftone, InkFunction, PredefinedSpot, Screen, SpotFunction, TransferFunction, TransferFunctions,
};
pub use icc::{IccClass, IccColorSpace, IccProfile, ToneCurve};
pub use image::{AlternateImage, ImageOptions, ImageSource};
pub use image_effect::ColorAdjustment;
pub use inline_image::InlineImage;
pub use invoice::{Invoice, InvoiceFile, InvoiceProfile, InvoiceReport};
pub use language::{MultiLanguageText, is_language_identifier, is_language_tag};
pub use marked::{Artifact, ArtifactSubtype, ArtifactType, Edge, SpanProperties};
pub use measure::{
    FractionStyle, Measure, NumberFormat, RectilinearMeasure, Ruler, Viewport, format_measurement, viewport_at,
};
pub use media::{
    FloatingWindow, MediaClip, MediaClipKind, MediaCriteria, MediaDuration, MediaFit, MediaOffset, MediaOptions,
    MediaPlayers, MediaRange, MediaRendition, MediaSource, MediaWindow, Monitor, OffScreen, PlayOptions, Rendition,
    RenditionAction, RenditionId, RenditionKind, RenditionOperation, Resizing, ScreenAnnotation, ScreenOptions,
    SoftwareIdentifier, TemporaryFiles, WindowOrigin, WindowPlace,
};
pub use metadata::Metadata;
pub use metadata_reader::ObjectMetadata;
pub use multimedia::{ArtworkInfo, ConfigurationInfo, MediaInfo, MultimediaInfo, MultimediaKind, ViewInfo};
pub use names::NameTree;
pub use navigation::{Destination, LabelStyle, Link, OutlineItem, PageLabel, Target, View};
pub use optimize::{OptimizeOptions, Optimized};
pub use optional::{
    BaseState, Intent, Layer, LayerConfiguration, LayerContext, LayerEvent, LayerId, LayerInfo, LayerList, LayerUsage,
    Layers, ListMode, OptionalContent, PageElement, UserKind, Visibility, VisibleContent,
};
pub use output_intent::{OutputIntent, OutputIntentSubtype, ProfileReference, SpectralData};
pub use page_piece::{PagePiece, PieceInfo};
pub use page_text::{PageText, TextGlyph, TextLine, TextOptions, TextReader, TextWord};
pub use part::{DocumentPart, PartId, PartInfo, PartTree, PartValue};
pub use pattern::{TilingPattern, TilingType};
pub use pdfa::PdfaLevel;
pub use pdfa_convert::{PdfaChange, PdfaConversion, PdfaOptions};
pub use pdfx::PdfxReport;
pub use presentation::{
    Article, ArticleId, Duplex, Guideline, Motion, PageBox, PageLayout, PageMode, PresentationStep, PrintScaling,
    ReadingDirection, Transition, TransitionStyle, ViewerPreferences,
};
pub use presentation_check::ArticleInfo;
pub use production::{MarkDetails, PrinterMark, Separation, Trapped};
pub use reader::{Document, DocumentForThread, LinkEntry, OutlineEntry, PageInfo};
pub use redaction::{Redacted, RedactedPage, RedactionOptions, RedactionReport, RedactionTrace};
pub use reference::{ImportedPage, PageReference, PageReferenceInfo, TargetMatch};
pub use requirement::{Requirement, RequirementInfo, RequirementKind};
pub use rich_media::{
    CommandArgument, RichMedia, RichMediaAnnotation, RichMediaCommand, RichMediaConfiguration, RichMediaId,
    RichMediaInstance, RichMediaKind, RichMediaSettings,
};
pub use rich_text::{
    FontStretch, Paragraph, ParagraphAlign, RichText, Script, TabAlign, TabStop, TextFormat, TextRun, Underline,
    VerticalAlign,
};
pub use seed_value::{CertificateSeed, LockDocument, Seed, SeedPurpose, SeedValues};
pub use shading::{ColorFunction, Geometry, MeshEdge, MeshVertex, Patch, Shading};
pub use shading_reader::DrawnShading;
pub use shadow::{Bevel, Shadow, Silhouette, SoftImage};
pub use signature::{AllowedChanges, AuthenticationMethod, FieldLock, SignatureFormat, SignatureOptions};
pub use standard::StandardType;
pub use structure::{Element, ElementId, ElementType, NamespaceId, PhoneticAlphabet};
pub use svg::SvgImage;
pub use swiss_payment::{SwissLanguage, SwissPaymentPart, SwissSeparation};
pub use tags::{AttributeObject, StructureElement, StructureKid, StructureTree};
pub use telchar_file::{
    Access, DeveloperExtension, Encryption, EncryptionAlgorithm, EncryptionInfo, Permissions, XrefMode,
};
pub use telchar_filters::{CcittParams, Jbig2Image, JpxChannel, JpxChannelKind, JpxColorSpace, JpxImage};
pub use telchar_images::{StencilMask, TiffFile};
pub use template::{ImportedPages, InsertedPages, PageTemplate};
pub use text::{FontId, ShapedText, TextRenderingMode};
pub use text_effect::{TextLook, TextOutline, TextPaint};
pub use transparency::{SoftMask, TransparencyGroup};
pub use type3::{Type3Font, Type3Glyph};
pub use verify::{
    SignatureInfo, SignatureKind, SignatureProblem, SignatureReport, TimeSource, ValidationRecord, VerificationOptions,
};
pub use view3d::{
    Axis3D, Background3D, BoxSize, Camera, Clipping, CrossSection, FieldDiameter, InstanceData, InstanceIndex,
    Lighting, Matrix3D, Node3D, Point3D, Projection3D, RenderMode, RenderStyle, View3D, ViewTarget,
};
pub use wtpdf::WtpdfLevel;
pub use xfdf::XfdfFile;
pub use xmp::{Xmp, XmpItem, XmpProperty, XmpValue};
pub use xmp_schema::{XmpCategory, XmpPropertyDescription, XmpSchema, XmpTypeDescription};
