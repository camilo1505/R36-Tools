//! `gamelist.xml` document model: parse, preserve, update, serialize and write atomically.
//!
//! The parser keeps unknown elements, attributes and text values exactly as they
//! appear in the file, so applying metadata never destroys user data. XML is
//! parsed with `roxmltree` with DTDs disabled (no XXE) and the writer always
//! re-escapes text and attribute values.

use std::fs::{self, File};
use std::io::Write;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::{CoreError, Result};

/// Canonical order of the known `gamelist.xml` fields.
pub const KNOWN_FIELDS: &[&str] = &[
    "name",
    "desc",
    "developer",
    "publisher",
    "genre",
    "players",
    "releasedate",
    "rating",
    "image",
    "thumbnail",
    "marquee",
    "video",
    "fanart",
    "titleshot",
    "screenshot",
];

/// Fields backed by a media file downloaded into `images/` or `videos/`.
const MEDIA_FIELDS: &[&str] = &[
    "image",
    "thumbnail",
    "marquee",
    "video",
    "fanart",
    "titleshot",
    "screenshot",
];

const GAME_TAG: &str = "game";
const PATH_TAG: &str = "path";
const ROOT_TAG: &str = "gameList";

/// Returns the known fields in canonical order.
pub fn known_fields() -> &'static [&'static str] {
    KNOWN_FIELDS
}

/// Returns `true` when the field is backed by a media file.
pub fn is_media_field(field: &str) -> bool {
    MEDIA_FIELDS.contains(&field)
}

/// Metadata values for a single game, keyed by canonical field names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct MetadataFields {
    pub name: Option<String>,
    pub desc: Option<String>,
    pub developer: Option<String>,
    pub publisher: Option<String>,
    pub genre: Option<String>,
    pub players: Option<String>,
    pub releasedate: Option<String>,
    pub rating: Option<String>,
    pub image: Option<String>,
    pub thumbnail: Option<String>,
    pub marquee: Option<String>,
    pub video: Option<String>,
    pub fanart: Option<String>,
    pub titleshot: Option<String>,
    pub screenshot: Option<String>,
}

impl MetadataFields {
    fn slot(&self, field: &str) -> Option<&Option<String>> {
        match field {
            "name" => Some(&self.name),
            "desc" => Some(&self.desc),
            "developer" => Some(&self.developer),
            "publisher" => Some(&self.publisher),
            "genre" => Some(&self.genre),
            "players" => Some(&self.players),
            "releasedate" => Some(&self.releasedate),
            "rating" => Some(&self.rating),
            "image" => Some(&self.image),
            "thumbnail" => Some(&self.thumbnail),
            "marquee" => Some(&self.marquee),
            "video" => Some(&self.video),
            "fanart" => Some(&self.fanart),
            "titleshot" => Some(&self.titleshot),
            "screenshot" => Some(&self.screenshot),
            _ => None,
        }
    }

    fn slot_mut(&mut self, field: &str) -> Option<&mut Option<String>> {
        match field {
            "name" => Some(&mut self.name),
            "desc" => Some(&mut self.desc),
            "developer" => Some(&mut self.developer),
            "publisher" => Some(&mut self.publisher),
            "genre" => Some(&mut self.genre),
            "players" => Some(&mut self.players),
            "releasedate" => Some(&mut self.releasedate),
            "rating" => Some(&mut self.rating),
            "image" => Some(&mut self.image),
            "thumbnail" => Some(&mut self.thumbnail),
            "marquee" => Some(&mut self.marquee),
            "video" => Some(&mut self.video),
            "fanart" => Some(&mut self.fanart),
            "titleshot" => Some(&mut self.titleshot),
            "screenshot" => Some(&mut self.screenshot),
            _ => None,
        }
    }

    /// Returns a non-empty value for a known field, or `None`.
    pub fn get(&self, field: &str) -> Option<&str> {
        self.slot(field)
            .and_then(|value| value.as_deref())
            .filter(|value| !value.trim().is_empty())
    }

    /// Sets a known field; unknown fields are ignored.
    pub fn set(&mut self, field: &str, value: String) {
        if let Some(slot) = self.slot_mut(field) {
            *slot = Some(value);
        }
    }

    /// Iterates the non-empty values in canonical field order.
    pub fn iter(&self) -> impl Iterator<Item = (&'static str, &str)> {
        KNOWN_FIELDS
            .iter()
            .filter_map(|field| self.get(field).map(|value| (*field, value)))
    }
}

/// Normalizes a `<path>` value for matching: backslashes become slashes, the
/// leading `./` is stripped, duplicate slashes collapse and `.`/`..` resolve
/// without ever escaping the system folder.
pub fn normalize_game_path(path: &str) -> String {
    let trimmed = path.trim().replace('\\', "/");
    let without_prefix = trimmed.trim_start_matches("./");
    let mut components: Vec<&str> = Vec::new();
    for part in without_prefix.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                // Never escape: dropping the component keeps the path inside.
                components.pop();
            }
            other => components.push(other),
        }
    }
    components.join("/")
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// What will happen to a single field during an upsert.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldChangeAction {
    Add,
    KeepExisting,
    Unchanged,
}

/// A single field change reported by an upsert.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldChange {
    pub field: String,
    pub current: Option<String>,
    pub proposed: Option<String>,
    pub action: FieldChangeAction,
}

/// A parsed `gamelist.xml` preserving unknown content, or an empty document
/// when the file was missing.
#[derive(Debug, Clone)]
pub struct GameList {
    exists: bool,
    original_hash: String,
    root_attributes: Vec<(String, String)>,
    entries: Vec<XmlNode>,
}

/// A generic XML element; used to preserve unknown tags, attributes and text.
#[derive(Debug, Clone, PartialEq, Eq)]
struct XmlNode {
    tag: String,
    attributes: Vec<(String, String)>,
    text: String,
    children: Vec<XmlNode>,
}

impl XmlNode {
    fn new(tag: &str, text: impl Into<String>) -> Self {
        Self {
            tag: tag.to_string(),
            attributes: Vec::new(),
            text: text.into(),
            children: Vec::new(),
        }
    }

    fn child_text(&self, tag: &str) -> Option<&str> {
        self.children
            .iter()
            .find(|child| child.tag == tag)
            .map(|child| child.text.as_str())
    }

    fn child_mut(&mut self, tag: &str) -> Option<&mut XmlNode> {
        self.children.iter_mut().find(|child| child.tag == tag)
    }

    /// Non-empty, trimmed direct text of a child element.
    fn trimmed_child_text(&self, tag: &str) -> Option<String> {
        self.child_text(tag)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string)
    }
}

impl GameList {
    /// Loads a `gamelist.xml`. A missing file yields an empty document with
    /// `exists() == false`; invalid XML or a wrong root element is an error.
    pub fn load(path: &Path) -> Result<Self> {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::missing());
            }
            Err(error) => return Err(error.into()),
        };
        let hash = format!("{:016x}", fnv1a64(&bytes));
        let text = String::from_utf8(bytes)
            .map_err(|_| CoreError::InvalidData("gamelist.xml is not valid UTF-8".to_string()))?;
        Self::parse_document(&text, true, hash)
    }

    /// Parses a `gamelist.xml` from a string (`exists()` is `true`).
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(xml: &str) -> Result<Self> {
        let hash = format!("{:016x}", fnv1a64(xml.as_bytes()));
        Self::parse_document(xml, true, hash)
    }

    fn missing() -> Self {
        Self {
            exists: false,
            original_hash: "missing".to_string(),
            root_attributes: Vec::new(),
            entries: Vec::new(),
        }
    }

    fn parse_document(xml: &str, exists: bool, hash: String) -> Result<Self> {
        let text = xml.strip_prefix('\u{feff}').unwrap_or(xml);
        if text.contains("<!DOCTYPE") {
            return Err(CoreError::InvalidData(
                "gamelist.xml must not contain a DOCTYPE/DTD declaration".to_string(),
            ));
        }
        let options = roxmltree::ParsingOptions {
            allow_dtd: false,
            ..roxmltree::ParsingOptions::default()
        };
        let document = roxmltree::Document::parse_with_options(text, options).map_err(|error| {
            CoreError::InvalidData(format!("gamelist.xml is not valid XML: {error}"))
        })?;
        let root = document.root_element();
        let root_tag = root.tag_name().name();
        if root_tag != ROOT_TAG {
            return Err(CoreError::InvalidData(format!(
                "gamelist.xml root element must be <gameList>, found <{root_tag}>"
            )));
        }
        let root_attributes = root
            .attributes()
            .map(|attribute| (attribute.name().to_string(), attribute.value().to_string()))
            .collect();
        let entries = root
            .children()
            .filter(|node| node.node_type() == roxmltree::NodeType::Element)
            .map(parse_element)
            .collect();
        Ok(Self {
            exists,
            original_hash: hash,
            root_attributes,
            entries,
        })
    }

    /// Whether the document was loaded from an existing file.
    pub fn exists(&self) -> bool {
        self.exists
    }

    /// FNV-1a 64 hash (hex) of the original bytes, or `"missing"`.
    pub fn original_hash(&self) -> &str {
        &self.original_hash
    }

    /// Number of `<game>` entries at the root level.
    pub fn game_count(&self) -> usize {
        self.entries
            .iter()
            .filter(|entry| entry.tag == GAME_TAG)
            .count()
    }

    fn games(&self) -> impl Iterator<Item = &XmlNode> {
        self.entries.iter().filter(|entry| entry.tag == GAME_TAG)
    }

    fn find_game(&self, game_path: &str) -> Option<&XmlNode> {
        let wanted = normalize_game_path(game_path);
        if wanted.is_empty() {
            return None;
        }
        self.games().find(|game| {
            game.trimmed_child_text(PATH_TAG)
                .map(|path| normalize_game_path(&path))
                .is_some_and(|path| path == wanted)
        })
    }

    /// Returns the known metadata fields of the `<game>` whose `<path>`
    /// matches the given path (compared normalized).
    pub fn get_game_fields(&self, game_path: &str) -> Option<MetadataFields> {
        let game = self.find_game(game_path)?;
        Some(fields_from_game(game))
    }

    /// Returns every `<game>` entry's normalized `<path>` and known fields.
    pub fn all_games(&self) -> Vec<(String, MetadataFields)> {
        self.games()
            .filter_map(|game| {
                let path = game.trimmed_child_text(PATH_TAG)?;
                Some((normalize_game_path(&path), fields_from_game(game)))
            })
            .collect()
    }

    /// Non-mutating preview of what `upsert_game` would do.
    pub fn preview_upsert(&self, game_path: &str, proposed: &MetadataFields) -> Vec<FieldChange> {
        let existing = self
            .find_game(game_path)
            .map(fields_from_game)
            .unwrap_or_default();
        let mut changes = Vec::new();
        for field in KNOWN_FIELDS {
            let Some(value) = proposed.get(field) else {
                continue;
            };
            match existing.get(field) {
                Some(current) => changes.push(FieldChange {
                    field: (*field).to_string(),
                    current: Some(current.to_string()),
                    proposed: Some(value.to_string()),
                    action: FieldChangeAction::KeepExisting,
                }),
                None => changes.push(FieldChange {
                    field: (*field).to_string(),
                    current: None,
                    proposed: Some(value.to_string()),
                    action: FieldChangeAction::Add,
                }),
            }
        }
        changes
    }

    /// Applies the proposed fields to the matching `<game>` (fill-missing
    /// policy): non-empty existing fields are never touched and unknown
    /// elements/attributes are preserved. A `<game>` without a `<path>` (or a
    /// missing game) is treated as unmatched, so a new entry is appended.
    pub fn upsert_game(&mut self, game_path: &str, proposed: &MetadataFields) -> Vec<FieldChange> {
        let path_value = game_path.trim();
        let mut changes = Vec::new();
        let matched = self.find_game_mut(game_path);
        match matched {
            Some(game) => {
                for field in KNOWN_FIELDS {
                    apply_field_to_game(game, field, proposed, &mut changes);
                }
            }
            None => {
                let mut game = XmlNode::new(GAME_TAG, "");
                game.children.push(XmlNode::new(PATH_TAG, path_value));
                for field in KNOWN_FIELDS {
                    let Some(value) = proposed.get(field) else {
                        continue;
                    };
                    game.children.push(XmlNode::new(field, value));
                    changes.push(FieldChange {
                        field: (*field).to_string(),
                        current: None,
                        proposed: Some(value.to_string()),
                        action: FieldChangeAction::Add,
                    });
                }
                self.entries.push(game);
            }
        }
        changes
    }

    /// Removes the `<game>` matching `game_path` and returns its serialized
    /// XML (`<game>...</game>`), preserving unknown child elements and
    /// attributes. Returns `None` when no entry matches.
    pub fn remove_game(&mut self, game_path: &str) -> Option<String> {
        let wanted = normalize_game_path(game_path);
        if wanted.is_empty() {
            return None;
        }
        let index = self.entries.iter().position(|entry| {
            entry.tag == GAME_TAG
                && entry
                    .trimmed_child_text(PATH_TAG)
                    .map(|path| normalize_game_path(&path))
                    .is_some_and(|path| path == wanted)
        })?;
        let node = self.entries.remove(index);
        let mut out = String::new();
        write_node(&node, 0, &mut out);
        Some(out.trim_end().to_string())
    }

    /// Inserts a previously serialized `<game>...</game>` entry. Parses with
    /// DTDs disabled and rejects malformed XML, non-`<game>` roots or a
    /// duplicate normalized `<path>`.
    pub fn insert_game_xml(&mut self, entry_xml: &str) -> Result<()> {
        let trimmed = entry_xml.trim();
        if trimmed.is_empty() {
            return Err(CoreError::InvalidData(
                "gamelist entry must not be empty".to_string(),
            ));
        }
        if trimmed.contains("<!DOCTYPE") {
            return Err(CoreError::InvalidData(
                "gamelist entry must not contain a DOCTYPE/DTD declaration".to_string(),
            ));
        }
        let wrapped = format!("<{ROOT_TAG}>{trimmed}</{ROOT_TAG}>");
        let options = roxmltree::ParsingOptions {
            allow_dtd: false,
            ..roxmltree::ParsingOptions::default()
        };
        let document =
            roxmltree::Document::parse_with_options(&wrapped, options).map_err(|error| {
                CoreError::InvalidData(format!("gamelist entry is not valid XML: {error}"))
            })?;
        let root = document.root_element();
        let mut element_nodes = root
            .children()
            .filter(|node| node.node_type() == roxmltree::NodeType::Element);
        let Some(first) = element_nodes.next() else {
            return Err(CoreError::InvalidData(
                "gamelist entry must contain one <game> element".to_string(),
            ));
        };
        if element_nodes.next().is_some() {
            return Err(CoreError::InvalidData(
                "gamelist entry must contain exactly one <game> element".to_string(),
            ));
        }
        let node = parse_element(first);
        if node.tag != GAME_TAG {
            return Err(CoreError::InvalidData(format!(
                "gamelist entry root must be <{GAME_TAG}>, found <{}>",
                node.tag
            )));
        }
        if let Some(path) = node.trimmed_child_text(PATH_TAG) {
            let normalized = normalize_game_path(&path);
            if self.find_game(&normalized).is_some() {
                return Err(CoreError::InvalidData(format!(
                    "gamelist already contains an entry for {normalized}"
                )));
            }
        }
        self.entries.push(node);
        Ok(())
    }

    fn find_game_mut(&mut self, game_path: &str) -> Option<&mut XmlNode> {
        let wanted = normalize_game_path(game_path);
        if wanted.is_empty() {
            return None;
        }
        self.entries.iter_mut().find(|entry| {
            entry.tag == GAME_TAG
                && entry
                    .trimmed_child_text(PATH_TAG)
                    .map(|path| normalize_game_path(&path))
                    .is_some_and(|path| path == wanted)
        })
    }

    /// Serializes the document: XML declaration, preserved root attributes and
    /// children, 2-space indentation and escaped text/attribute values.
    pub fn serialize(&self) -> String {
        let mut out = String::new();
        out.push_str("<?xml version=\"1.0\"?>\n");
        out.push('<');
        out.push_str(ROOT_TAG);
        write_attributes(&self.root_attributes, &mut out);
        out.push_str(">\n");
        for entry in &self.entries {
            write_node(entry, 1, &mut out);
        }
        out.push_str("</");
        out.push_str(ROOT_TAG);
        out.push_str(">\n");
        out
    }

    /// Writes the document with a temp file + rename in the target directory.
    pub fn save_atomic(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let xml = self.serialize();
        let tmp_path = path.with_file_name(".gamelist.xml.tmp");
        let result = write_atomic(&xml, &tmp_path, path);
        if result.is_err() {
            let _ = fs::remove_file(&tmp_path);
        }
        result.map_err(CoreError::from)
    }
}

fn write_atomic(xml: &str, tmp_path: &Path, target: &Path) -> std::io::Result<()> {
    let mut file = File::create(tmp_path)?;
    file.write_all(xml.as_bytes())?;
    file.sync_all()?;
    drop(file);
    // Best-effort: keep the existing target's permissions on the new file.
    if let Ok(metadata) = fs::metadata(target)
        && metadata.is_file()
    {
        let _ = fs::set_permissions(tmp_path, metadata.permissions());
    }
    fs::rename(tmp_path, target)?;
    Ok(())
}

fn apply_field_to_game(
    game: &mut XmlNode,
    field: &'static str,
    proposed: &MetadataFields,
    changes: &mut Vec<FieldChange>,
) {
    let Some(value) = proposed.get(field) else {
        if let Some(current) = game.trimmed_child_text(field) {
            changes.push(FieldChange {
                field: field.to_string(),
                current: Some(current),
                proposed: None,
                action: FieldChangeAction::Unchanged,
            });
        }
        return;
    };
    match game.trimmed_child_text(field) {
        Some(current) => changes.push(FieldChange {
            field: field.to_string(),
            current: Some(current),
            proposed: Some(value.to_string()),
            action: FieldChangeAction::KeepExisting,
        }),
        None => {
            match game.child_mut(field) {
                Some(child) => child.text = value.to_string(),
                None => game.children.push(XmlNode::new(field, value)),
            }
            changes.push(FieldChange {
                field: field.to_string(),
                current: None,
                proposed: Some(value.to_string()),
                action: FieldChangeAction::Add,
            });
        }
    }
}

fn fields_from_game(game: &XmlNode) -> MetadataFields {
    let mut fields = MetadataFields::default();
    for field in KNOWN_FIELDS {
        if let Some(value) = game.trimmed_child_text(field) {
            fields.set(field, value);
        }
    }
    fields
}

fn parse_element(node: roxmltree::Node<'_, '_>) -> XmlNode {
    let mut element = XmlNode {
        tag: node.tag_name().name().to_string(),
        attributes: node
            .attributes()
            .map(|attribute| (attribute.name().to_string(), attribute.value().to_string()))
            .collect(),
        text: String::new(),
        children: Vec::new(),
    };
    for child in node.children() {
        match child.node_type() {
            roxmltree::NodeType::Text => {
                element.text.push_str(child.text().unwrap_or_default());
            }
            roxmltree::NodeType::Element => element.children.push(parse_element(child)),
            // Comments and processing instructions are dropped safely.
            _ => {}
        }
    }
    element
}

fn write_attributes(attributes: &[(String, String)], out: &mut String) {
    for (name, value) in attributes {
        out.push(' ');
        out.push_str(name);
        out.push_str("=\"");
        write_escaped_attribute(value, out);
        out.push('"');
    }
}

fn write_node(node: &XmlNode, indent: usize, out: &mut String) {
    for _ in 0..indent {
        out.push_str("  ");
    }
    out.push('<');
    out.push_str(&node.tag);
    write_attributes(&node.attributes, out);
    if node.children.is_empty() {
        if node.text.trim().is_empty() {
            out.push_str(" />\n");
        } else {
            out.push('>');
            write_escaped_text(&node.text, out);
            out.push_str("</");
            out.push_str(&node.tag);
            out.push_str(">\n");
        }
        return;
    }
    out.push_str(">\n");
    if !node.text.trim().is_empty() {
        for _ in 0..indent + 1 {
            out.push_str("  ");
        }
        write_escaped_text(&node.text, out);
        out.push('\n');
    }
    for child in &node.children {
        write_node(child, indent + 1, out);
    }
    for _ in 0..indent {
        out.push_str("  ");
    }
    out.push_str("</");
    out.push_str(&node.tag);
    out.push_str(">\n");
}

fn write_escaped_text(text: &str, out: &mut String) {
    for character in text.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
}

fn write_escaped_attribute(value: &str, out: &mut String) {
    write_escaped_text(value, out);
}
