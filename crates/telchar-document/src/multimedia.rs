//! Reading renditions, 3D artwork and rich media of existing documents
//! (ISO 32000-2 clause 13). Writing them is in [`crate::media`],
//! [`crate::artwork`] and [`crate::rich_media`].

use crate::annotation::AnnotationId;
use crate::annotation_reader::{annotation_list, text};
use crate::attachment::FileEntry;
use crate::geometry::Rect;
use crate::names::NameTree;
use crate::navigation::read_tree;
use crate::reader::{Document, PageInfo};
use crate::structure::err;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use telchar_syntax::{Dictionary, IndirectBody, Object, ObjectId, Result, Stream, read_text_string};

/// How many renditions and clips are followed, so that damaged files do not
/// take forever.
pub(crate) const MAX_RENDITIONS: usize = 10_000;

/// How many views, files and media the annotations of a page can list
/// together: many annotations can share the same long lists.
const MAX_LISTED: usize = 100_000;

/// One of the media that a rendition can play.
#[derive(Debug, Clone, PartialEq)]
pub struct MediaInfo {
    /// `N` of the media rendition.
    pub rendition: Option<String>,
    /// `N` of the clip.
    pub clip: Option<String>,
    /// `CT`: the media type.
    pub media_type: Option<String>,
    /// The file; `None` for form XObjects and for players without input.
    pub file: Option<FileEntry>,
    /// Whether only a part of it is played.
    pub is_section: bool,
}

/// A view of 3D artwork (Table 315).
#[derive(Debug, Clone, PartialEq)]
pub struct ViewInfo {
    /// The view dictionary, if it is an object of its own.
    pub id: Option<ObjectId>,
    /// `XN`: the name for users.
    pub name: String,
    /// `IN`: the name for actions.
    pub internal_name: Option<String>,
    /// All entries.
    pub dict: Dictionary,
}

/// 3D artwork (Table 311).
#[derive(Debug, Clone, PartialEq)]
pub struct ArtworkInfo {
    /// The stream, for [`Document::artwork_data`].
    pub stream: ObjectId,
    /// `Subtype`: the format, such as `U3D`.
    pub format: String,
    /// `VA`: the views.
    pub views: Vec<ViewInfo>,
    /// The index of the view that the annotation shows first; `None` for that
    /// of the artwork.
    pub first_view: Option<usize>,
}

/// A scene of rich media (Table 342).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigurationInfo {
    /// `Name`
    pub name: Option<String>,
    /// `Subtype`, such as `Video`.
    pub kind: String,
    /// The kind of each instance and the name of its file.
    pub instances: Vec<(String, String)>,
}

/// What an annotation plays or shows.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum MultimediaKind {
    /// A screen annotation: what the actions of the document can play in it,
    /// in the order in which viewers try it.
    Screen(Vec<MediaInfo>),
    /// 3D artwork.
    Artwork(ArtworkInfo),
    /// Rich media.
    RichMedia {
        /// The files, with their names.
        assets: Vec<(String, FileEntry)>,
        /// The scenes.
        configurations: Vec<ConfigurationInfo>,
        /// The views of 3D artwork.
        views: Vec<ViewInfo>,
    },
}

/// An annotation that plays media or shows 3D artwork.
#[derive(Debug, Clone, PartialEq)]
pub struct MultimediaInfo {
    /// The annotation.
    pub annotation: Option<AnnotationId>,
    /// Its area.
    pub rect: Rect,
    /// `T`: the title of a screen annotation.
    pub title: Option<String>,
    /// `Contents`: a description.
    pub contents: Option<String>,
    /// What it plays or shows.
    pub kind: MultimediaKind,
}

/// The kind of a multimedia annotation, without sound and movie annotations,
/// which are deprecated.
pub(crate) const SUBTYPES: [&str; 3] = ["Screen", "3D", "RichMedia"];

fn too_many() -> telchar_syntax::Error {
    err("the annotations of the page have too many views, files and media")
}

/// A 3D stream that annotations can share.
pub(crate) struct SharedArtwork {
    pub(crate) dict: Dictionary,
    pub(crate) views: Vec<ViewInfo>,
    /// Why the views cannot be read.
    problem: Option<String>,
}

/// The 3D streams that were read already.
pub(crate) type KnownArtworks = BTreeMap<ObjectId, Rc<SharedArtwork>>;

impl Document<'_> {
    /// The annotations of a page that play media or show 3D artwork: screen,
    /// 3D and rich media annotations. Sound and movie annotations are
    /// deprecated and not included.
    pub fn multimedia(&self, page: &PageInfo) -> Result<Vec<MultimediaInfo>> {
        let file = self.file();
        let mut actions = None;
        let mut artworks = KnownArtworks::new();
        let mut listed = 0;
        let mut out = Vec::new();
        for object in annotation_list(file, page)? {
            let Object::Dictionary(dict) = file.resolve(&object)? else { continue };
            let Some(subtype) = dict.get_name("Subtype") else { continue };
            let id = object.as_reference();
            let kind = if *subtype == "Screen" {
                if actions.is_none() {
                    let mut by_annotation: BTreeMap<_, Vec<_>> = BTreeMap::new();
                    for action in self.actions()?.into_iter().filter(|a| a.kind == "Rendition") {
                        by_annotation.entry(action.dict.get_reference("AN")).or_default().push(action);
                    }
                    actions = Some(by_annotation);
                }
                let mut media = Vec::new();
                // Many actions can play the same rendition.
                let mut played = BTreeSet::new();
                let own = id.and_then(|_| actions.as_ref()?.get(&id));
                for action in own.into_iter().flatten() {
                    if action.dict.get_reference("R").is_none_or(|rendition| played.insert(rendition)) {
                        for new in self.media_of(action.dict.get("R").unwrap_or(&Object::Null))? {
                            if !media.contains(&new) {
                                media.push(new);
                            }
                        }
                    }
                }
                listed += media.len();
                MultimediaKind::Screen(media)
            } else if *subtype == "3D" {
                let Some((id, artwork)) = self.shared_artwork(&dict, &mut artworks)? else { continue };
                listed += artwork.views.len();
                if listed > MAX_LISTED {
                    return Err(too_many());
                }
                let artwork = self.artwork_info(&dict, id, &artwork)?;
                MultimediaKind::Artwork(artwork)
            } else if *subtype == "RichMedia" {
                let kind = self.rich_media_info(&dict)?;
                if let MultimediaKind::RichMedia { assets, views, .. } = &kind {
                    listed += assets.len() + views.len();
                }
                kind
            } else {
                continue;
            };
            if listed > MAX_LISTED {
                return Err(too_many());
            }
            out.push(MultimediaInfo {
                annotation: id.map(|object| AnnotationId { object, existing: true }),
                rect: Rect::from_object(&file.resolve(dict.get("Rect").unwrap_or(&Object::Null))?)?,
                title: text(file, &dict, "T")?.filter(|_| *subtype == "Screen"),
                contents: text(file, &dict, "Contents")?,
                kind,
            });
        }
        Ok(out)
    }

    /// The renditions with names (`Renditions`, 7.7.4), and what each can
    /// play.
    pub fn renditions(&self) -> Result<Vec<(String, Vec<MediaInfo>)>> {
        let mut out = Vec::new();
        for (name, value) in self.name_tree(NameTree::Renditions)? {
            out.push((read_text_string(&name), self.media_of(&value)?));
        }
        Ok(out)
    }

    /// What a rendition can play (13.2.3), in the order in which viewers try
    /// it: the first one whose criteria the viewer and the user meet. The
    /// criteria are not evaluated.
    pub fn media_of(&self, rendition: &Object) -> Result<Vec<MediaInfo>> {
        let file = self.file();
        let mut out = Vec::new();
        let mut seen = BTreeSet::new();
        let mut stack = vec![rendition.clone()];
        let mut count = 0;
        while let Some(object) = stack.pop() {
            count += 1;
            if count > MAX_RENDITIONS {
                return Err(err("there are too many renditions"));
            }
            // A selector that contains itself would never end.
            if object.as_reference().is_some_and(|id| !seen.insert(id)) {
                continue;
            }
            let Object::Dictionary(dict) = file.resolve(&object)? else { continue };
            match dict.get("S").map(|s| file.resolve(s)).transpose()?.as_ref().and_then(Object::as_name) {
                Some(s) if *s == "SR" => {
                    let list = dict.get("R").map(|r| file.resolve(r)).transpose()?;
                    stack.extend(list.as_ref().and_then(Object::as_array).unwrap_or_default().iter().rev().cloned());
                }
                Some(s) if *s == "MR" => out.push(self.media_rendition(&dict)?),
                _ => {}
            }
        }
        Ok(out)
    }

    fn media_rendition(&self, rendition: &Dictionary) -> Result<MediaInfo> {
        let file = self.file();
        let mut info = MediaInfo {
            rendition: text(file, rendition, "N")?,
            clip: None,
            media_type: None,
            file: None,
            is_section: false,
        };
        let Some(mut clip) = self.resolved_dictionary(rendition, "C")? else { return Ok(info) };
        info.clip = text(file, &clip, "N")?;
        for _ in 0..MAX_RENDITIONS {
            if !clip.get_name("S").is_some_and(|s| *s == "MCS") {
                info.media_type = text(file, &clip, "CT")?;
                let data = clip.get("D").cloned().unwrap_or(Object::Null);
                let is_stream = match data.as_reference() {
                    Some(id) => matches!(file.get(id)?, Some(IndirectBody::Stream(_))),
                    None => data == Object::Null,
                };
                if !is_stream {
                    info.file = Some(self.file_entry(&data)?);
                }
                return Ok(info);
            }
            info.is_section = true;
            let Some(next) = self.resolved_dictionary(&clip, "D")? else { return Ok(info) };
            clip = next;
        }
        Err(err("the sections of a media clip have no end (D, Table 288)"))
    }

    /// The stream of the artwork of a 3D annotation (`3DD`, Table 309), also
    /// if it is shared.
    pub(crate) fn artwork_stream(&self, annotation: &Dictionary) -> Result<Option<(ObjectId, Stream)>> {
        match self.artwork_id(annotation, &KnownArtworks::new())? {
            Some(id) => self.stream_object(id),
            None => Ok(None),
        }
    }

    fn artwork_id(&self, annotation: &Dictionary, known: &KnownArtworks) -> Result<Option<ObjectId>> {
        let Some(id) = annotation.get_reference("3DD") else {
            // A 3D reference dictionary can be direct.
            let reference = self.resolved_dictionary(annotation, "3DD")?;
            return Ok(reference.and_then(|d| d.get_reference("3DD")));
        };
        if known.contains_key(&id) || self.file().stream_dictionary(id)?.is_some() {
            return Ok(Some(id));
        }
        Ok(self.resolved_dictionary(annotation, "3DD")?.and_then(|d| d.get_reference("3DD")))
    }

    /// The 3D stream of an annotation without its data. Each stream is read
    /// once, because many annotations can show it.
    pub(crate) fn shared_artwork(
        &self,
        annotation: &Dictionary,
        known: &mut KnownArtworks,
    ) -> Result<Option<(ObjectId, Rc<SharedArtwork>)>> {
        let Some(id) = self.artwork_id(annotation, known)? else { return Ok(None) };
        if let Some(artwork) = known.get(&id) {
            return Ok(Some((id, Rc::clone(artwork))));
        }
        let Some(dict) = self.file().stream_dictionary(id)? else { return Ok(None) };
        let (views, problem) = match self.view_list(&dict, "VA") {
            Ok(views) => (views, None),
            Err(e) => (Vec::new(), Some(e.message)),
        };
        let artwork = Rc::new(SharedArtwork { dict, views, problem });
        known.insert(id, Rc::clone(&artwork));
        Ok(Some((id, artwork)))
    }

    fn stream_object(&self, id: ObjectId) -> Result<Option<(ObjectId, Stream)>> {
        Ok(match self.file().get(id)? {
            Some(IndirectBody::Stream(stream)) => Some((id, stream)),
            _ => None,
        })
    }

    fn artwork_info(&self, annotation: &Dictionary, id: ObjectId, artwork: &SharedArtwork) -> Result<ArtworkInfo> {
        let SharedArtwork { dict, views, problem } = artwork;
        if let Some(problem) = problem {
            return Err(err(problem.clone()));
        }
        let own = annotation.get("3DV").map(|v| self.view_index(v, views)).transpose()?.flatten();
        let first_view = match own {
            Some(index) => Some(index),
            None => dict.get("DV").map(|v| self.view_index(v, views)).transpose()?.flatten(),
        };
        let format = dict.get_name("Subtype").map(|n| String::from_utf8_lossy(n.as_bytes()).into_owned());
        Ok(ArtworkInfo { stream: id, format: format.unwrap_or_default(), views: views.clone(), first_view })
    }

    /// The file with 3D artwork, as it is in the document.
    pub fn artwork_data(&self, artwork: &ArtworkInfo) -> Result<Vec<u8>> {
        match self.stream_object(artwork.stream)? {
            Some((_, stream)) => self.stream_data(&stream),
            None => Err(err(format!("the 3D artwork {} is not a stream (13.6.3)", artwork.stream))),
        }
    }

    /// The views in an array.
    pub(crate) fn view_list(&self, dict: &Dictionary, key: &str) -> Result<Vec<ViewInfo>> {
        let file = self.file();
        let list = dict.get(key).map(|v| file.resolve(v)).transpose()?;
        let mut out = Vec::new();
        for object in list.as_ref().and_then(Object::as_array).unwrap_or_default() {
            let Object::Dictionary(dict) = file.resolve(object)? else {
                return Err(err(format!("the items of {key} shall be 3D views (13.6.4)")));
            };
            out.push(ViewInfo {
                id: object.as_reference(),
                name: text(file, &dict, "XN")?.unwrap_or_default(),
                internal_name: text(file, &dict, "IN")?,
                dict,
            });
        }
        Ok(out)
    }

    /// The index of the view that `value` selects: a number, name, or the
    /// view itself (Tables 309 and 311). `None` if it is not in the list.
    pub(crate) fn view_index(&self, value: &Object, views: &[ViewInfo]) -> Result<Option<usize>> {
        if let Some(id) = value.as_reference()
            && let Some(index) = views.iter().position(|v| v.id == Some(id))
        {
            return Ok(Some(index));
        }
        Ok(match self.file().resolve(value)? {
            Object::Integer(index) => usize::try_from(index).ok().filter(|i| *i < views.len()),
            Object::String(name) => {
                let name = read_text_string(name.as_bytes());
                views.iter().position(|v| *v.internal_name.as_ref().unwrap_or(&v.name) == name)
            }
            Object::Name(name) if name == "F" && !views.is_empty() => Some(0),
            Object::Name(name) if name == "L" => views.len().checked_sub(1),
            Object::Dictionary(dict) => views.iter().position(|v| v.dict == dict),
            _ => None,
        })
    }

    fn rich_media_info(&self, annotation: &Dictionary) -> Result<MultimediaKind> {
        let content = self.resolved_dictionary(annotation, "RichMediaContent")?.unwrap_or_default();
        Ok(MultimediaKind::RichMedia {
            assets: self.rich_media_assets(&content)?,
            configurations: self.rich_media_configurations(&content)?,
            views: self.view_list(&content, "Views")?,
        })
    }

    pub(crate) fn rich_media_assets(&self, content: &Dictionary) -> Result<Vec<(String, FileEntry)>> {
        let mut out = Vec::new();
        let Some(tree) = content.get("Assets") else { return Ok(out) };
        for (key, value) in read_tree(self.file(), tree, false)? {
            let Object::String(key) = key else { continue };
            out.push((read_text_string(key.as_bytes()), self.file_entry(&value)?));
        }
        Ok(out)
    }

    fn rich_media_configurations(&self, content: &Dictionary) -> Result<Vec<ConfigurationInfo>> {
        let file = self.file();
        let list = |dict: &Dictionary, key: &str| {
            let list = dict.get(key).map(|o| file.resolve(o)).transpose()?;
            let items = list.as_ref().and_then(Object::as_array).unwrap_or_default().iter();
            let items = items.map(|o| Ok(file.resolve(o)?.as_dictionary().cloned().unwrap_or_default()));
            items.collect::<Result<Vec<Dictionary>>>()
        };
        let kind = |d: &Dictionary| d.get_name("Subtype").map(|n| String::from_utf8_lossy(n.as_bytes()).into_owned());
        let mut out = Vec::new();
        for configuration in list(content, "Configurations")? {
            let mut instances = Vec::new();
            for instance in list(&configuration, "Instances")? {
                let asset = instance.get("Asset").map(|a| self.file_entry(a)).transpose()?;
                instances.push((kind(&instance).unwrap_or_default(), asset.map(|a| a.name).unwrap_or_default()));
            }
            out.push(ConfigurationInfo {
                name: text(file, &configuration, "Name")?,
                kind: kind(&configuration).unwrap_or_default(),
                instances,
            });
        }
        Ok(out)
    }
}
