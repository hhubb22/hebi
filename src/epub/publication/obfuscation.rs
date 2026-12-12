//! IDPF font obfuscation is a ZIP-member transform, not an access grant.
use super::*;
use sha1::{Digest, Sha1};
use std::collections::BTreeSet;

const ENC: &str = "http://www.w3.org/2001/04/xmlenc#";
const DC: &str = "http://purl.org/dc/elements/1.1/";

pub(in crate::epub) struct Fonts {
    paths: BTreeSet<String>,
    mask: [u8; 20],
}

impl Fonts {
    pub(super) fn parse(
        package: Node<'_, '_>,
        manifest: &BTreeMap<String, Resource>,
        data: &[u8],
    ) -> Result<Self> {
        let doc = xml(data)?;
        let root = doc.root_element();
        if !root.has_tag_name((OCF, "encryption")) {
            return Err(Invalid);
        }
        let resources: BTreeMap<_, _> = manifest.values().map(|r| (r.path.as_str(), r)).collect();
        let mut paths = BTreeSet::new();
        for entry in root.children().filter(Node::is_element) {
            if !entry.has_tag_name((ENC, "EncryptedData"))
                || attr(child(entry, ENC, "EncryptionMethod")?, "Algorithm")?
                    != "http://www.idpf.org/2008/embedding"
            {
                return Err(Error::UnsupportedEncryption);
            }
            let cipher = child(entry, ENC, "CipherData")?;
            let reference = child(cipher, ENC, "CipherReference")?;
            if cipher.children().filter(Node::is_element).count() != 1
                || reference.children().any(|n| n.is_element())
            {
                return Err(Error::UnsupportedEncryption);
            }
            // OCF CipherReference is relative to the container root, not META-INF.
            let path = resolve("", attr(reference, "URI")?).map_err(|_| Error::InvalidPath)?;
            let resource = resources.get(path.as_str()).ok_or(Error::InvalidPath)?;
            if !matches!(
                resource.media_type.as_str(),
                "font/ttf" | "font/otf" | "application/font-sfnt" | "application/vnd.ms-opentype"
            ) {
                return Err(Error::UnsupportedEncryption);
            }
            if !paths.insert(path) {
                return Err(Error::DuplicatePath);
            }
        }
        if paths.is_empty() {
            return Err(Invalid);
        }
        let id = attr(package, "unique-identifier")?;
        let mut matches = child(package, OPF, "metadata")?
            .children()
            .filter(|node| node.attribute("id") == Some(id));
        let identifier = matches.next().ok_or(Invalid)?;
        if matches.next().is_some()
            || !identifier.has_tag_name((DC, "identifier"))
            || identifier.children().any(|n| n.is_element())
        {
            return Err(Invalid);
        }
        let mut hash = Sha1::new();
        let mut empty = true;
        for text in identifier
            .children()
            .filter(Node::is_text)
            .filter_map(|n| n.text())
        {
            for part in text
                .split([' ', '\t', '\n', '\r'])
                .filter(|s| !s.is_empty())
            {
                hash.update(part.as_bytes());
                empty = false;
            }
        }
        if empty {
            return Err(Invalid);
        }
        Ok(Self {
            paths,
            mask: hash.finalize().into(),
        })
    }

    pub(in crate::epub) fn restore(&self, path: &str, bytes: &mut [u8]) -> bool {
        if !self.paths.contains(path) {
            return false;
        }
        for (i, byte) in bytes.iter_mut().take(1040).enumerate() {
            *byte ^= self.mask[i % self.mask.len()];
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_xml_whitespace_is_removed_and_only_the_declared_prefix_changes() {
        let package = xml(r#"<package xmlns="http://www.idpf.org/2007/opf" unique-identifier="b">
            <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
            <dc:identifier id="a">other</dc:identifier>
            <dc:identifier id="b"> 标&#9;识&#13;A&#10;<!--x-->b </dc:identifier></metadata></package>"#.as_bytes()).unwrap();
        let font = Resource {
            id: "f".into(),
            path: "a b.ttf".into(),
            media_type: "font/ttf".into(),
            properties: Vec::new(),
            fallback: None,
        };
        let manifest = BTreeMap::from([(font.id.clone(), font)]);
        let xml = r##"<encryption xmlns="urn:oasis:names:tc:opendocument:xmlns:container" xmlns:e="http://www.w3.org/2001/04/xmlenc#">
            <e:EncryptedData><e:EncryptionMethod Algorithm="http://www.idpf.org/2008/embedding"/>
            <e:CipherData><e:CipherReference URI="./a%20b.ttf"/></e:CipherData></e:EncryptedData></encryption>"##;
        let parse = |s: &str| Fonts::parse(package.root_element(), &manifest, s.as_bytes());
        let fonts = parse(xml).unwrap();
        // SHA-1 of the UTF-8 bytes of 标识Ab, computed independently.
        let expected = [
            0x0b, 0xfa, 0x59, 0x24, 0x17, 0xff, 0x2f, 0x60, 0xe8, 0x6c, 0x05, 0xe9, 0x1d, 0x0f,
            0x5e, 0xca, 0x9d, 0x26, 0x0b, 0xbc,
        ];
        for len in [0, 13, 1039, 1040, 1041, 2048] {
            let mut data = vec![0xa5; len];
            assert!(!fonts.restore("other.ttf", &mut data));
            assert!(fonts.restore("a b.ttf", &mut data));
            for (i, byte) in data.iter().enumerate() {
                assert_eq!(
                    *byte,
                    if i < 1040 {
                        0xa5 ^ expected[i % 20]
                    } else {
                        0xa5
                    }
                );
            }
        }
        for path in [
            "../a%20b.ttf",
            "https://example.org/a",
            "undeclared",
            "a%2Fb.ttf",
        ] {
            assert_eq!(
                parse(&xml.replace("./a%20b.ttf", path)).err(),
                Some(Error::InvalidPath)
            );
        }
        assert_eq!(
            parse(&xml.replace(
                "http://www.idpf.org/2008/embedding",
                "http://ns.adobe.com/pdf/enc#RC"
            ))
            .err(),
            Some(Error::UnsupportedEncryption)
        );
    }
}
