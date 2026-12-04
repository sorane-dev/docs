// SPDX-License-Identifier: AGPL-3.0-only

use roxmltree::Document;
use url::Url;

use crate::{Error, structured_preview::xml_references};

const INSTANCE: &str = "http://www.xbrl.org/2003/instance";
const LINK: &str = "http://www.xbrl.org/2003/linkbase";
const XLINK: &str = "http://www.w3.org/1999/xlink";

/// Discover the schema entry points explicitly linked from an XBRL instance.
/// The instance URI supplies the base for relative references.
pub fn schema_references(bytes: &[u8], location: &Url) -> Result<Vec<Url>, Error> {
    let text =
        std::str::from_utf8(bytes).map_err(|_| Error::new("XBRL file is not valid UTF-8"))?;
    let document = Document::parse(text).map_err(|error| Error::xml("XBRL", error))?;
    let root = document.root_element();
    if !root.has_tag_name((INSTANCE, "xbrl")) {
        return Err(Error::new("Not an XBRL instance document"));
    }
    root.children()
        .filter(|node| node.has_tag_name((LINK, "schemaRef")))
        .map(|node| {
            let href = node
                .attribute((XLINK, "href"))
                .filter(|value| !value.trim().is_empty())
                .ok_or_else(|| Error::new("XBRL schemaRef requires xlink:href"))?;
            xml_references::resolve(href, node, location)
        })
        .collect()
}
