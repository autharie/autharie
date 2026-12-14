#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SvgRefusal {
    NotSvg,
    ActiveContent,
}

pub fn check(bytes: &[u8]) -> Result<(), SvgRefusal> {
    let text = std::str::from_utf8(bytes).map_err(|_| SvgRefusal::NotSvg)?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let root = after_prolog(text)?;

    if !root.starts_with('<') || root.starts_with("<!") || root.starts_with("<?") {
        return Err(SvgRefusal::NotSvg);
    }
    if root.starts_with("</") {
        return Err(SvgRefusal::NotSvg);
    }

    let rest = start_tag(&root[1..], true)?;
    scan(rest)
}

fn after_prolog(mut rest: &str) -> Result<&str, SvgRefusal> {
    loop {
        rest = rest.trim_start_matches(char::is_whitespace);
        if let Some(tail) = rest.strip_prefix("<?") {
            rest = skip_past(tail, "?>")?;
        } else if let Some(tail) = rest.strip_prefix("<!--") {
            rest = skip_past(tail, "-->")?;
        } else if let Some(tail) = rest.strip_prefix("<!DOCTYPE") {
            rest = skip_doctype(tail)?;
        } else {
            return Ok(rest);
        }
    }
}

fn skip_past<'a>(text: &'a str, end: &str) -> Result<&'a str, SvgRefusal> {
    text.find(end)
        .map(|index| &text[index + end.len()..])
        .ok_or(SvgRefusal::NotSvg)
}

fn skip_doctype(text: &str) -> Result<&str, SvgRefusal> {
    let mut quote = None;

    for (index, byte) in text.bytes().enumerate() {
        match (quote, byte) {
            (Some(open), byte) if byte == open => quote = None,
            (Some(_), _) => {}
            (None, b'"' | b'\'') => quote = Some(byte),
            (None, b'[') => return Err(SvgRefusal::NotSvg),
            (None, b'>') => return Ok(&text[index + 1..]),
            (None, _) => {}
        }
    }

    Err(SvgRefusal::NotSvg)
}

fn scan(mut rest: &str) -> Result<(), SvgRefusal> {
    while let Some(open) = rest.find('<') {
        rest = &rest[open..];

        if let Some(tail) = rest.strip_prefix("<!--") {
            rest = skip_past(tail, "-->")?;
        } else if let Some(tail) = rest.strip_prefix("<![CDATA[") {
            rest = skip_past(tail, "]]>")?;
        } else if let Some(tail) = rest.strip_prefix("<?") {
            rest = skip_past(tail, "?>")?;
        } else if rest.starts_with("<!") {
            return Err(SvgRefusal::NotSvg);
        } else if let Some(tail) = rest.strip_prefix("</") {
            rest = skip_past(tail, ">")?;
        } else {
            rest = start_tag(&rest[1..], false)?;
        }
    }

    Ok(())
}

fn is_name_end(character: char) -> bool {
    character.is_whitespace() || matches!(character, '/' | '>')
}

fn local_name(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

fn start_tag(input: &str, is_root: bool) -> Result<&str, SvgRefusal> {
    let name_end = input.find(is_name_end).ok_or(SvgRefusal::NotSvg)?;
    let name = &input[..name_end];
    let local = local_name(name);

    if name.is_empty() || (is_root && local != "svg") {
        return Err(SvgRefusal::NotSvg);
    }
    if local.eq_ignore_ascii_case("script") || local.eq_ignore_ascii_case("foreignObject") {
        return Err(SvgRefusal::ActiveContent);
    }

    let mut rest = &input[name_end..];
    loop {
        rest = rest.trim_start();
        if let Some(tail) = rest.strip_prefix('>') {
            return Ok(tail);
        }
        if let Some(tail) = rest.strip_prefix("/>") {
            return Ok(tail);
        }

        let attribute_end = rest
            .find(|character: char| is_name_end(character) || character == '=')
            .ok_or(SvgRefusal::NotSvg)?;
        let attribute = &rest[..attribute_end];
        if attribute.is_empty() {
            return Err(SvgRefusal::NotSvg);
        }
        if is_event_handler(attribute) {
            return Err(SvgRefusal::ActiveContent);
        }

        rest = rest[attribute_end..].trim_start();
        if let Some(tail) = rest.strip_prefix('=') {
            let (value, after) = attribute_value(tail.trim_start())?;
            if is_script_url(value) {
                return Err(SvgRefusal::ActiveContent);
            }
            rest = after;
        }
    }
}

fn is_event_handler(attribute: &str) -> bool {
    [attribute, local_name(attribute)].iter().any(|name| {
        name.get(..2)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("on"))
    })
}

fn attribute_value(text: &str) -> Result<(&str, &str), SvgRefusal> {
    match text.chars().next() {
        Some(quote @ ('"' | '\'')) => {
            let body = &text[1..];
            let close = body.find(quote).ok_or(SvgRefusal::NotSvg)?;
            Ok((&body[..close], &body[close + 1..]))
        }
        Some(_) => {
            let end = text
                .find(|character: char| character.is_whitespace() || character == '>')
                .ok_or(SvgRefusal::NotSvg)?;
            Ok((&text[..end], &text[end..]))
        }
        None => Err(SvgRefusal::NotSvg),
    }
}

fn is_script_url(value: &str) -> bool {
    value.split(';').any(|part| {
        let squeezed: String = part
            .chars()
            .filter(|character| !character.is_whitespace() && !character.is_control())
            .flat_map(char::to_lowercase)
            .collect();

        squeezed.starts_with("javascript:")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn verdict(text: &str) -> Result<(), SvgRefusal> {
        check(text.as_bytes())
    }

    const PLAIN: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10"/></svg>"#;

    #[test]
    fn a_plain_svg_is_accepted() {
        assert_eq!(verdict(PLAIN), Ok(()));
    }

    #[test]
    fn a_byte_order_mark_a_declaration_a_comment_and_a_doctype_may_precede_the_root() {
        let with_bom = format!("\u{feff}{PLAIN}");
        let with_prolog = format!(
            "\u{feff}\n<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!-- made by hand -->\n\
             <!DOCTYPE svg PUBLIC \"-//W3C//DTD SVG 1.1//EN\" \"http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd\">\n  {PLAIN}\n"
        );

        assert_eq!(verdict(&with_bom), Ok(()));
        assert_eq!(verdict(&with_prolog), Ok(()));
        assert_eq!(verdict(&format!("  \r\n\t{PLAIN}")), Ok(()));
        assert_eq!(verdict("<svg/>"), Ok(()));
        assert_eq!(verdict("<svg:svg xmlns:svg=\"x\"></svg:svg>"), Ok(()));
    }

    #[test]
    fn a_document_whose_root_is_not_svg_is_not_an_svg() {
        for text in [
            "",
            "   ",
            "just some text",
            "<?xml version=\"1.0\"?><html></html>",
            "<html><svg></svg></html>",
            "<SVG></SVG>",
            "<svgx></svgx>",
            "<!-- svg --><div/>",
            "text <svg/>",
            "</svg>",
            "<![CDATA[<svg/>]]>",
            "<svg",
            "<svg width=\"1\"",
            "<?xml version=\"1.0\"?",
            "<!-- never closed <svg/>",
            "<!DOCTYPE svg [<!ENTITY x \"y\">]><svg/>",
            "<!DOCTYPE svg <svg/>",
        ] {
            assert_eq!(verdict(text), Err(SvgRefusal::NotSvg), "{text}");
        }
    }

    #[test]
    fn what_is_not_utf_8_is_not_an_svg() {
        let mut bytes = b"<svg>".to_vec();
        bytes.extend([0xFF, 0xFE, 0xFD]);
        bytes.extend(b"</svg>");

        assert_eq!(check(&bytes), Err(SvgRefusal::NotSvg));
        assert_eq!(check(&[0x89, b'P', b'N', b'G']), Err(SvgRefusal::NotSvg));
    }

    #[test]
    fn a_script_element_is_active_content_in_any_case_and_with_any_prefix() {
        for text in [
            "<svg><script>alert(1)</script></svg>",
            "<svg><script/></svg>",
            "<svg><SCRIPT>alert(1)</SCRIPT></svg>",
            "<svg><ScRiPt src=\"x.js\"/></svg>",
            "<svg xmlns:svg=\"http://www.w3.org/2000/svg\"><svg:script>1</svg:script></svg>",
            "<svg><g><g><script\n>1</script></g></g></svg>",
            "<svg><script\t/></svg>",
        ] {
            assert_eq!(verdict(text), Err(SvgRefusal::ActiveContent), "{text}");
        }
    }

    #[test]
    fn a_foreign_object_is_active_content_in_any_case_and_with_any_prefix() {
        for text in [
            "<svg><foreignObject><div/></foreignObject></svg>",
            "<svg><foreignobject/></svg>",
            "<svg><FOREIGNOBJECT/></svg>",
            "<svg><svg:foreignObject/></svg>",
        ] {
            assert_eq!(verdict(text), Err(SvgRefusal::ActiveContent), "{text}");
        }
    }

    #[test]
    fn an_event_handler_attribute_is_active_content_in_any_case() {
        for text in [
            "<svg onload=\"alert(1)\"></svg>",
            "<svg><rect ONCLICK =\"alert(1)\"/></svg>",
            "<svg><rect OnMouseOver='x'/></svg>",
            "<svg><rect onclick = alert(1) /></svg>",
            "<svg><rect fill=\"red\"\nonfocus=\"x\"/></svg>",
            "<svg><rect xlink:onclick=\"x\"/></svg>",
            "<svg><rect on/></svg>",
        ] {
            assert_eq!(verdict(text), Err(SvgRefusal::ActiveContent), "{text}");
        }
    }

    #[test]
    fn any_attribute_starting_with_on_is_refused_as_the_spec_says_even_when_harmless() {
        assert_eq!(
            verdict("<svg><rect one=\"1\"/></svg>"),
            Err(SvgRefusal::ActiveContent)
        );
        assert_eq!(
            verdict("<svg><rect only=\"1\"/></svg>"),
            Err(SvgRefusal::ActiveContent)
        );
    }

    #[test]
    fn a_javascript_url_is_active_content_whatever_its_case_and_spacing() {
        for text in [
            "<svg><a href=\"javascript:alert(1)\"><text>x</text></a></svg>",
            "<svg><a xlink:href=\" JaVaScRiPt:alert(1)\"/></svg>",
            "<svg><a href=\"\n\tjavascript:alert(1)\"/></svg>",
            "<svg><a href=\"java\tscr\nipt\r:alert(1)\"/></svg>",
            "<svg><a href='JAVASCRIPT:alert(1)'/></svg>",
            "<svg><a href=javascript:alert(1)></a></svg>",
            "<svg><a href = \"javascript:alert(1)\"/></svg>",
            "<svg><animate attributeName=\"href\" values=\"#a;javascript:alert(1)\"/></svg>",
            "<svg><set attributeName=\"href\" to=\"javascript:alert(1)\"/></svg>",
        ] {
            assert_eq!(verdict(text), Err(SvgRefusal::ActiveContent), "{text}");
        }
    }

    #[test]
    fn a_javascript_url_written_with_character_references_is_out_of_scope_and_left_to_the_csp() {
        assert_eq!(
            verdict("<svg><a href=\"&#106;avascript:alert(1)\"/></svg>"),
            Ok(())
        );
    }

    #[test]
    fn harmless_content_is_accepted() {
        for text in [
            "<svg><text>a script, a javascript: link and an onload handler</text></svg>",
            "<svg><title>scripture</title><desc>foreign objects</desc></svg>",
            "<svg><!-- <script>alert(1)</script> --><rect/></svg>",
            "<svg><style><![CDATA[ .a { fill: red } <script> ]]></style></svg>",
            "<svg><a href=\"https://example.com/javascript:\"/></svg>",
            "<svg><a href=\"#javascript:\"/></svg>",
            "<svg><image href=\"data:image/png;base64,AAAA\"/></svg>",
            "<svg><rect data-on=\"1\" fill=\"url(#a)\" style=\"fill:red\"/></svg>",
            "<svg><?xml-stylesheet href=\"a.css\"?><rect/></svg>",
            "<svg><g></g></svg><!-- trailing -->",
            "<svg><title>é — 日本語</title></svg>",
        ] {
            assert_eq!(verdict(text), Ok(()), "{text}");
        }
    }

    #[test]
    fn a_body_that_stops_inside_a_tag_is_refused() {
        for text in [
            "<svg><rect fill=\"red",
            "<svg><rect fill=",
            "<svg><rect =\"x\"/></svg>",
            "<svg><",
            "<svg><!ENTITY x \"y\"></svg>",
            "<svg><! ></svg>",
            "<svg>< script>1</script></svg>",
        ] {
            assert_eq!(verdict(text), Err(SvgRefusal::NotSvg), "{text}");
        }
    }
}
