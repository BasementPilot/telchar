//! Reading renditions, 3D artwork and rich media of existing documents
//! (ISO 32000-2 clause 13). Writing them is in [`crate::media`],
//! [`crate::artwork`] and [`crate::rich_media`].

use crate::annotation::AnnotationId;
use crate::annotation_reader::{annotation_list, text};
use crate::attachment::FileEntry;
use crate::decode::decode_stream;
use crate::geometry::Rect;
use crate::names::NameTree;
use crate::navigation::read_tree;
use crate::reader::{Document, PageInfo};
use crate::structure::err;
use telchar_syntax::{Dictionary, IndirectBody, Object, ObjectId, Result, Stream, decode_text_string};
use std::collections::BTreeSet;

/// How many renditions and clips are followed, so that damaged files do not
/// take forever.
pub(crate) const MAX_RENDITIONS: usize = 10_000;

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

impl Document<'_> {
    /// The annotations of a page that play media or show 3D artwork: screen,
    /// 3D and rich media annotations. Sound and movie annotations are
    /// deprecated and not included.
    pub fn multimedia(&self, page: &PageInfo) -> Result<Vec<MultimediaInfo>> {
        let file = self.file();
        let mut actions = None;
        let mut out = Vec::new();
        for object in annotation_list(file, page)? {
            let Object::Dictionary(dict) = file.resolve(&object)? else { continue };
            let Some(subtype) = dict.get_name("Subtype") else { continue };
            let id = object.as_reference();
            let kind = if *subtype == "Screen" {
                if actions.is_none() {
                    actions = Some(self.actions()?);
                }
                let mut media = Vec::new();
                // Many actions can play the same rendition.
                let mut played = BTreeSet::new();
                for action in actions.iter().flatten().filter(|a| a.kind == "Rendition") {
                    let rendition = action.dict.get_reference("R");
                    if id.is_some()
                        && action.dict.get_reference("AN") == id
                        && rendition.is_none_or(|rendition| played.insert(rendition))
                    {
                        for new in self.media_of(action.dict.get("R").unwrap_or(&Object::Null))? {
                            if !media.contains(&new) {
                                media.push(new);
                            }
                        }
                    }
                }
                MultimediaKind::Screen(media)
            } else if *subtype == "3D" {
                let Some(artwork) = self.artwork_info(&dict)? else { continue };
                MultimediaKind::Artwork(artwork)
            } else if *subtype == "RichMedia" {
                self.rich_media_info(&dict)?
            } else {
                continue;
            };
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
            out.push((decode_text_string(&name)?.text, self.media_of(&value)?));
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
        let Some(mut id) = annotation.get_reference("3DD") else {
            // A 3D reference dictionary can be direct.
            let reference = self.resolved_dictionary(annotation, "3DD")?;
            return match reference.and_then(|d| d.get_reference("3DD")) {
                Some(id) => self.stream_object(id),
                None => Ok(None),
            };
        };
        if let Some(IndirectBody::Object(Object::Dictionary(reference))) = self.file().get(id)? {
            let Some(inner) = reference.get_reference("3DD") else { return Ok(None) };
            id = inner;
        }
        self.stream_object(id)
    }

    fn stream_object(&self, id: ObjectId) -> Result<Option<(ObjectId, Stream)>> {
        Ok(match self.file().get(id)? {
            Some(IndirectBody::Stream(stream)) => Some((id, stream)),
            _ => None,
        })
    }

    fn artwork_info(&self, annotation: &Dictionary) -> Result<Option<ArtworkInfo>> {
        let Some((id, stream)) = self.artwork_stream(annotation)? else { return Ok(None) };
        let views = self.view_list(&stream.dict, "VA")?;
        let own = annotation.get("3DV").map(|v| self.view_index(v, &views)).transpose()?.flatten();
        let first_view = match own {
            Some(index) => Some(index),
            None => stream.dict.get("DV").map(|v| self.view_index(v, &views)).transpose()?.flatten(),
        };
        let format = stream.dict.get_name("Subtype").map(|n| String::from_utf8_lossy(n.as_bytes()).into_owned());
        Ok(Some(ArtworkInfo { stream: id, format: format.unwrap_or_default(), views, first_view }))
    }

    /// The file with 3D artwork, as it is in the document.
    pub fn artwork_data(&self, artwork: &ArtworkInfo) -> Result<Vec<u8>> {
        match self.stream_object(artwork.stream)? {
            Some((_, stream)) => decode_stream(&stream),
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
                let name = decode_text_string(name.as_bytes())?.text;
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
            out.push((decode_text_string(key.as_bytes())?.text, self.file_entry(&value)?));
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
