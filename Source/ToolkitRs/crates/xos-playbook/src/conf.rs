use anyhow::{anyhow, Result};
use roxmltree::{Document, Node};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum PageKind {
    Radio,
    RadioImage,
    Checkbox,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FeatureOption {
    pub name: String,
    pub text: String,
    pub description: String,
    pub checked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FeaturePage {
    pub kind: PageKind,
    pub description: String,
    pub default_option: Option<String>,
    pub is_required: bool,
    pub options: Vec<FeatureOption>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Default)]
pub struct PlaybookConf {
    pub name: String,
    pub username: String,
    pub title: String,
    pub short_description: String,
    pub description: String,
    pub progress_text: String,
    pub version: String,
    pub unique_id: String,
    pub upgradable_from: String,
    pub supported_builds: Vec<String>,
    pub requirements: Vec<String>,
    pub git: String,
    pub website: String,
    pub pages: Vec<FeaturePage>,
}

fn child<'a, 'b>(node: Node<'a, 'b>, name: &str) -> Option<Node<'a, 'b>> {
    node.children().find(|c| c.is_element() && c.tag_name().name() == name)
}

fn child_text(node: Node, name: &str) -> String {
    child(node, name)
        .and_then(|c| c.text())
        .map(|t| t.trim().to_string())
        .unwrap_or_default()
}

fn list_text(node: Node, name: &str) -> Vec<String> {
    child(node, name)
        .map(|c| {
            c.children()
                .filter(|e| e.is_element())
                .map(|e| e.text().unwrap_or("").trim().to_string())
                .filter(|t| !t.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn parse_bool(value: Option<&str>, default: bool) -> bool {
    match value.map(|v| v.trim().to_ascii_lowercase()) {
        Some(v) if v == "true" => true,
        Some(v) if v == "false" => false,
        _ => default,
    }
}

fn parse_page(node: Node) -> Option<FeaturePage> {
    let kind = match node.tag_name().name() {
        "RadioPage" => PageKind::Radio,
        "RadioImagePage" => PageKind::RadioImage,
        "CheckboxPage" => PageKind::Checkbox,
        _ => return None,
    };
    let default_option = node.attribute("DefaultOption").map(|s| s.trim().to_string());
    let mut options = Vec::new();
    if let Some(list) = child(node, "Options") {
        for opt in list.children().filter(|c| c.is_element()) {
            let name = child_text(opt, "Name");
            if name.is_empty() {
                continue;
            }
            let checked = match kind {
                PageKind::Checkbox => parse_bool(opt.attribute("IsChecked"), true),
                _ => default_option.as_deref() == Some(name.as_str()),
            };
            options.push(FeatureOption {
                text: child_text(opt, "Text"),
                description: child_text(opt, "Description"),
                name,
                checked,
            });
        }
    }
    Some(FeaturePage {
        kind,
        description: node.attribute("Description").unwrap_or("").to_string(),
        default_option,
        is_required: parse_bool(node.attribute("IsRequired"), false),
        options,
    })
}

pub fn parse_conf(bytes: &[u8]) -> Result<PlaybookConf> {
    let text = std::str::from_utf8(bytes).map_err(|e| anyhow!("playbook.conf is not valid UTF-8: {}", e))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let doc = Document::parse(text).map_err(|e| anyhow!("playbook.conf is not valid XML: {}", e))?;
    let root = doc.root_element();
    if root.tag_name().name() != "Playbook" {
        return Err(anyhow!("playbook.conf root element is '{}', expected 'Playbook'", root.tag_name().name()));
    }
    let pages = child(root, "FeaturePages")
        .map(|fp| fp.children().filter(|c| c.is_element()).filter_map(parse_page).collect())
        .unwrap_or_default();
    Ok(PlaybookConf {
        name: child_text(root, "Name"),
        username: child_text(root, "Username"),
        title: child_text(root, "Title"),
        short_description: child_text(root, "ShortDescription"),
        description: child_text(root, "Description"),
        progress_text: child_text(root, "ProgressText"),
        version: child_text(root, "Version"),
        unique_id: child_text(root, "UniqueId"),
        upgradable_from: child_text(root, "UpgradableFrom"),
        supported_builds: list_text(root, "SupportedBuilds"),
        requirements: list_text(root, "Requirements"),
        git: child_text(root, "Git"),
        website: child_text(root, "Website"),
        pages,
    })
}

pub fn default_options(conf: &PlaybookConf) -> Vec<String> {
    let mut out = Vec::new();
    for page in &conf.pages {
        match page.kind {
            PageKind::Checkbox => {
                out.extend(page.options.iter().filter(|o| o.checked).map(|o| o.name.clone()));
            }
            _ => {
                let chosen = page
                    .default_option
                    .clone()
                    .filter(|d| page.options.iter().any(|o| &o.name == d))
                    .or_else(|| page.options.first().map(|o| o.name.clone()));
                out.extend(chosen);
            }
        }
    }
    out
}

impl PlaybookConf {
    pub fn all_option_names(&self) -> Vec<&str> {
        self.pages
            .iter()
            .flat_map(|p| p.options.iter().map(|o| o.name.as_str()))
            .collect()
    }
}
