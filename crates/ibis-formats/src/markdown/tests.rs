    use super::*;

    #[test]
    fn fixed_layout_markdown_comments_do_not_become_document_text() {
        let markdown = b"<!-- fixed-layout-page: 1 -->\n\nShared document\n\n<!-- fixed-layout-diagnostic: Page 1: no extractable text -->\n";
        let opened = crate::open(import_markdown_to_docx_bytes(markdown).unwrap()).unwrap();
        let flow = opened.presentation.flow.unwrap();
        let text = ibis_doc_model::flow_command::all_paragraphs(&flow).iter().map(|p| p.text()).collect::<Vec<_>>();
        assert_eq!(text, ["Shared document"]);
    }

    #[test]
    fn docx_markdown_exports_text_box_pictures_in_source_order() {
        let emf = include_bytes!("../../../ibis-emf/tests/fixtures/shapes.emf");
        let wmf = include_bytes!("../../../ibis-emf/tests/fixtures/shapes.wmf");
        let markdown = format!(
            "Before.\n\n![first](data:image/x-emf;base64,{}){{width=20mm height=10mm}}\n\n![second](data:image/x-wmf;base64,{}){{width=30mm height=15mm}}",
            encode_base64(emf), encode_base64(wmf)
        );
        let mut package = ibis_ooxml::Package::open(import_markdown_to_docx_bytes(markdown.as_bytes()).unwrap()).unwrap();
        let part = "word/document.xml";
        let mut xml = String::from_utf8(package.read(part).unwrap()).unwrap();
        let drawings = xml.match_indices("<w:drawing").map(|(start, _)| {
            let end = start + xml[start..].find("</w:drawing>").unwrap() + "</w:drawing>".len();
            (start, end)
        }).collect::<Vec<_>>();
        let [(first_start, first_end), (second_start, second_end)] = drawings.as_slice() else {
            panic!("expected two source images");
        };
        let first = &xml[*first_start..*first_end];
        let second = &xml[*second_start..*second_end];
        let fallback = first.split_once("r:embed=\"").unwrap().1.split_once('"').unwrap().0;
        let box_drawing = format!(r#"<w:drawing xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><wp:inline><wp:extent cx="3600000" cy="1800000"/><wp:docPr id="99" name="Text box"/><a:graphic xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:cNvSpPr txBox="1"/><wps:spPr/><wps:txbx><w:txbxContent><w:p><w:r><w:t>Text box text</w:t><mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"><mc:Choice Requires="wps">{first}</mc:Choice><mc:Fallback><w:pict><v:shape xmlns:v="urn:schemas-microsoft-com:vml"><v:imagedata r:id="{fallback}"/></v:shape></w:pict></mc:Fallback></mc:AlternateContent></w:r></w:p><w:p><w:r>{second}</w:r></w:p></w:txbxContent></wps:txbx><wps:bodyPr/></wps:wsp></a:graphicData></a:graphic></wp:inline></w:drawing>"#);
        xml.replace_range(*second_start..*second_end, "");
        xml.replace_range(*first_start..*first_end, &box_drawing);
        package.set_bytes(part, xml.into_bytes());
        let docx = package.save(ibis_ooxml::SaveOptions::default()).unwrap();

        let mut opened = crate::open(docx).unwrap();
        let flow = std::sync::Arc::make_mut(opened.presentation.flow.as_mut().unwrap());
        let Block::Paragraph(before) = &mut flow.body[0] else { panic!("expected the first paragraph") };
        let FlowRunKind::Text(text) = &mut before.runs[0].kind else { panic!("expected text") };
        *text = "Edited.".to_string();
        let shape = ibis_doc_model::flow_command::all_paragraphs(flow).into_iter()
            .flat_map(|paragraph| &paragraph.runs)
            .find_map(|run| match &run.kind {
                FlowRunKind::Shape(shape) => Some(shape),
                _ => None,
            }).expect("expected the enclosing shape");
        assert!(shape.text_body().unwrap().paragraphs[0].runs.iter().any(|run| run.text == "Text box text"));

        let saved = opened.source.save(&opened.presentation, SaveOptions::default()).unwrap();
        let exported = export_docx_to_markdown(&saved).unwrap();
        let first = format!("![first](data:image/x-emf;base64,{}){{width=20mm height=10mm}}", encode_base64(emf));
        let second = format!("![second](data:image/x-wmf;base64,{}){{width=30mm height=15mm}}", encode_base64(wmf));
        assert_eq!(exported.trim(), format!("Edited.\n\n{first} {second}"));
        let package = ibis_ooxml::Package::open(saved).unwrap();
        let saved_xml = String::from_utf8(package.read(part).unwrap()).unwrap();
        assert!(saved_xml.contains("Text box text"));
        assert!(saved_xml.contains("imagedata"));
    }

    #[test]
    fn docx_markdown_round_trips_inline_and_floating_pictures() {
        let emf = include_bytes!("../../../ibis-emf/tests/fixtures/shapes.emf");
        let wmf = include_bytes!("../../../ibis-emf/tests/fixtures/shapes.wmf");
        let floating = format!("![floating](data:image/x-emf;base64,{}){{width=40.125mm height=30.25mm docx-crop=12500,5000,0,0 docx-transform=1800000,true,false docx-lum=-20000,35000 docx-duotone=224466,ffeedd docx-clear=ffffff docx-opacity=70000 docx-saturation=180000 docx-grayscale=true}}", encode_base64(emf));
        let inline = format!("![inline](data:image/x-wmf;base64,{}){{width=2.5mm height=2mm docx-crop=0,0,7500,2500 docx-transform=0,false,true docx-lum=10000,-5000 docx-duotone=101010,fefefe docx-clear=112233 docx-opacity=45000 docx-saturation=60000 docx-bilevel=35000}}", encode_base64(wmf));
        let source = format!("{floating}\n\n{inline}");
        let original = import_markdown_to_docx_bytes(source.as_bytes()).unwrap();
        let mut package = ibis_ooxml::Package::open(original).unwrap();
        let part = "word/document.xml";
        let xml = String::from_utf8(package.read(part).unwrap()).unwrap();
        let anchored = xml
            .replacen("<wp:inline", r#"<wp:anchor behindDoc="0" relativeHeight="17" allowOverlap="0""#, 1)
            .replacen("<wp:extent", r#"<wp:simplePos x="0" y="0"/><wp:positionH relativeFrom="page"><wp:posOffset>36000</wp:posOffset></wp:positionH><wp:positionV relativeFrom="paragraph"><wp:posOffset>-72000</wp:posOffset></wp:positionV><wp:extent"#, 1)
            .replacen("</wp:inline>", "</wp:anchor>", 1)
            .replacen("<wp:docPr", r#"<wp:wrapTopAndBottom distT="12700" distB="25400"/><wp:docPr"#, 1);
        assert_ne!(xml, anchored);
        package.set_bytes(part, anchored.into_bytes());
        let docx = package.save(ibis_ooxml::SaveOptions::default()).unwrap();
        let presentation = crate::read(&docx).unwrap();
        let source_flow = presentation.flow.as_ref().unwrap();
        let anchor = ibis_doc_model::flow_command::all_paragraphs(source_flow).into_iter()
            .flat_map(|p| &p.runs)
            .find_map(|run| match &run.kind {
                FlowRunKind::Shape(shape) => shape.floating.clone(),
                _ => None,
            }).unwrap();
        assert_eq!(anchor.wrap, "topAndBottom");
        assert_eq!(anchor.offset_x, 36_000);
        assert_eq!(anchor.offset_y, -72_000);
        let markdown = export_docx_to_markdown(&docx).unwrap();
        assert_eq!(markdown.matches(picture_anchor::ATTRIBUTE).count(), 1);
        assert_eq!(markdown.matches("docx-crop=").count(), 2);
        assert_eq!(markdown.matches("docx-transform=").count(), 2);
        assert_eq!(markdown.matches("docx-lum=").count(), 2);
        assert_eq!(markdown.matches("docx-duotone=").count(), 2);
        assert_eq!(markdown.matches("docx-clear=").count(), 2);
        assert_eq!(markdown.matches("docx-opacity=").count(), 2);
        assert_eq!(markdown.matches("docx-saturation=").count(), 2);
        assert!(markdown.contains("docx-bilevel=35000"));
        assert!(markdown.contains("docx-grayscale=true"));
        let slide = crate::read(&import_markdown_to_pptx_bytes(markdown.as_bytes()).unwrap()).unwrap();
        assert_eq!(
            slide.slides.iter().flat_map(|s| &s.shapes)
                .filter(|shape| matches!(shape.kind, ShapeKind::Picture(_))).count(),
            2
        );
        let rebuilt = import_markdown_to_docx_bytes(markdown.as_bytes()).unwrap();
        let presentation = crate::read(&rebuilt).unwrap();
        let flow = presentation.flow.as_ref().unwrap();
        let mut floating_count = 0;
        let pictures = ibis_doc_model::flow_command::all_paragraphs(flow).into_iter()
            .flat_map(|p| &p.runs)
            .filter_map(|run| match &run.kind {
                FlowRunKind::Picture { media, size, look } => {
                    assert_eq!(look.crop, parse_picture_crop("0,0,7500,2500").unwrap());
                    assert_eq!((look.rotation, look.flip_h, look.flip_v), (0, false, true));
                    assert_eq!(look.luminance, Some((10000, -5000)));
                    assert_eq!(look.duotone, Some((Rgb(0x101010), Rgb(0xfefefe))));
                    assert_eq!(look.clear, Some(Rgb(0x112233)));
                    assert_eq!(look.effects.opacity, Some(45_000));
                    assert_eq!(look.effects.saturation, Some(60_000));
                    assert_eq!(look.effects.bilevel, Some(35_000));
                    assert!(!look.effects.grayscale);
                    Some((presentation.media(*media).unwrap(), *size))
                }
                FlowRunKind::Shape(shape) => {
                    let ShapeKind::Picture(picture) = &shape.kind else { return None };
                    assert_eq!(shape.floating.as_ref(), Some(&anchor));
                    assert_eq!(picture.crop, parse_picture_crop("12500,5000,0,0").unwrap());
                    assert_eq!((shape.rotation, shape.flip_h, shape.flip_v), (1_800_000, true, false));
                    assert_eq!(picture.luminance, Some((-20000, 35000)));
                    assert_eq!(picture.duotone, Some((Rgb(0x224466), Rgb(0xffeedd))));
                    assert_eq!(picture.clear, Some(Rgb(0xffffff)));
                    assert_eq!(picture.effects.opacity, Some(70_000));
                    assert_eq!(picture.effects.saturation, Some(180_000));
                    assert_eq!(picture.effects.bilevel, None);
                    assert!(picture.effects.grayscale);
                    floating_count += 1;
                    Some((presentation.media(picture.media).unwrap(),
                        EmuSize::new(shape.frame.width, shape.frame.height)))
                }
                _ => None,
            }).collect::<Vec<_>>();
        assert_eq!(pictures.len(), 2);
        assert_eq!(floating_count, 1);
        for ((media, size), (format, original, width, height)) in pictures.into_iter().zip([
            (MediaFormat::Emf, emf.as_slice(), 1_444_500, 1_089_000),
            (MediaFormat::Wmf, wmf.as_slice(), 90_000, 72_000),
        ]) {
            assert_eq!(media.format, format);
            assert_eq!(media.data.as_ref(), original);
            assert_eq!(size, EmuSize::new(width, height));
        }
    }

    #[test]
    fn gfm_table_stays_in_a_nested_quote_within_its_list_item() {
        let source = concat!(
            "10. Evidence\n\n    > Review.\n    >\n",
            "    > > | Label | Status | Count |\n    > > | :--- | :---: | ---: |\n",
            "    > > | A \\| B | **Ready** | 42 |\n    > >\n    > > Still inside.\n",
            "    >\n    > Outer quote again.\n\n11. Publish\n\nOutside.\n",
        );
        let check = |presentation: &Presentation| {
            let flow = presentation.flow.as_deref().unwrap();
            let table = flow.body.iter().find_map(|block| match block {
                Block::Table(table) => Some(table),
                _ => None,
            }).unwrap();
            let (indent, _, _, base) = markdown_item_quote_style(table.style.as_ref().map(|style| style.id.as_str())).unwrap();
            assert_eq!(indent, 4);
            assert!(markdown_quote_style(markdown_quote_style(Some(base)).unwrap().1).is_some());
            assert!(table.rows[0].header && !table.rows[1].header);
            for (row, expected) in table.rows.iter().zip([["Label", "Status", "Count"], ["A | B", "Ready", "42"]]) {
                for ((cell, text), align) in row.cells.iter().zip(expected).zip([FlowAlign::Left, FlowAlign::Center, FlowAlign::Right]) {
                    let Block::Paragraph(p) = &cell.blocks[0] else { panic!() };
                    assert_eq!(p.direct.align, Some(align));
                    let actual: String = p.runs.iter().filter_map(|run| match &run.kind {
                        FlowRunKind::Text(text) => Some(text.as_str()),
                        _ => None,
                    }).collect();
                    assert_eq!(actual, text);
                }
            }
        };
        let opened = open_markdown(source.as_bytes().to_vec()).unwrap();
        check(&opened.presentation);
        let saved = export_presentation_to_markdown(&opened.presentation).unwrap();
        assert!(saved.contains("    > > | Label | Status | Count |\n    > > | :--- | :---: | ---: |\n    > > | A \\| B | **Ready** | 42 |\n    > >\n    > > Still inside."), "{saved}");
        assert!(saved.ends_with("    > Outer quote again.\n\n11. Publish\n\nOutside.\n"), "{saved}");
        let reopened = open_markdown(saved.as_bytes().to_vec()).unwrap();
        check(&reopened.presentation);
        assert_eq!(export_presentation_to_markdown(&reopened.presentation).unwrap(), saved);
        let docx = import_markdown_to_docx_bytes(source.as_bytes()).unwrap();
        check(&crate::read(&docx).unwrap());
        assert_eq!(export_docx_to_markdown(&docx).unwrap(), saved);
    }

    #[test]
    fn a_list_item_can_start_with_a_quoted_gfm_table() {
        let source = "- > | Name | Count |\n  > | :--- | ---: |\n  > | A | 42 |\n\n- Next.\n";
        let docx = import_markdown_to_docx_bytes(source.as_bytes()).unwrap();
        let saved = export_docx_to_markdown(&docx).unwrap();
        assert!(saved.starts_with("- \n  > | Name | Count |\n  > | :--- | ---: |"), "{saved}");
        let reopened = open_markdown(saved.as_bytes().to_vec()).unwrap();
        assert_eq!(export_presentation_to_markdown(&reopened.presentation).unwrap(), saved);
    }

    #[test]
    fn gfm_tables_keep_their_quote_depth_and_alignment_through_docx() {
        let source = concat!(
            "> Outer.\n>\n> > Inner.\n> >\n",
            "> > Name | Status | Count\n> > :--- | :---: | ---:\n",
            "> > A \\| B | **Ready** | 42\n> >\n> > After the table.\n",
            ">\n> Back outside the inner quote.\n\nOutside every quote.\n",
        );
        let check = |presentation: &Presentation| {
            let flow = presentation.flow.as_deref().unwrap();
            let tables: Vec<_> = flow.body.iter().filter_map(|block| match block {
                Block::Table(table) => Some(table),
                _ => None,
            }).collect();
            let [table] = tables.as_slice() else { panic!("expected one native table"); };
            let (_, base) = markdown_quote_style(table.style.as_ref().map(|style| style.id.as_str())).unwrap();
            assert!(markdown_quote_style(base).is_some());
            assert!(table.rows[0].header && !table.rows[1].header);
            for (row, expected) in table.rows.iter().zip([["Name", "Status", "Count"], ["A | B", "Ready", "42"]]) {
                for ((cell, text), align) in row.cells.iter().zip(expected)
                    .zip([FlowAlign::Left, FlowAlign::Center, FlowAlign::Right])
                {
                    let Block::Paragraph(p) = &cell.blocks[0] else { panic!() };
                    assert_eq!(p.direct.align, Some(align));
                    let text_runs: String = p.runs.iter().filter_map(|run| match &run.kind {
                        FlowRunKind::Text(text) => Some(text.as_str()),
                        _ => None,
                    }).collect();
                    assert_eq!(text_runs, text);
                }
            }
        };
        let opened = open_markdown(source.as_bytes().to_vec()).unwrap();
        check(&opened.presentation);
        let saved = export_presentation_to_markdown(&opened.presentation).unwrap();
        assert!(saved.contains("> > | Name | Status | Count |\n> > | :--- | :---: | ---: |\n> > | A \\| B | **Ready** | 42 |\n> >\n> > After the table."), "{saved}");
        assert!(saved.ends_with("> Back outside the inner quote.\n\nOutside every quote.\n"), "{saved}");
        let reopened = open_markdown(saved.as_bytes().to_vec()).unwrap();
        check(&reopened.presentation);
        assert_eq!(export_presentation_to_markdown(&reopened.presentation).unwrap(), saved);
        let docx = import_markdown_to_docx_bytes(source.as_bytes()).unwrap();
        check(&crate::read(&docx).unwrap());
        assert_eq!(export_docx_to_markdown(&docx).unwrap(), saved);
    }

    #[test]
    fn gfm_tables_keep_their_list_item_and_column_alignment_through_docx() {
        for (marker, indent, next) in [("10.", "    ", "11."), ("-", "  ", "-")] {
            let source = format!(
                "{marker} Check the evidence\n\n{indent}| Label | Status | Count |\n{indent}| :--- | :---: | ---: |\n{indent}| A \\| B | **Ready** | 42 |\n\n{next} Publish\n\nOutside.\n"
            );
            let check = |presentation: &Presentation| {
                let flow = presentation.flow.as_deref().unwrap();
                let [Block::Paragraph(item), Block::Table(table), Block::Paragraph(sibling), Block::Paragraph(outside)] =
                    flow.body.as_slice() else { panic!("expected an item, its table, a sibling, and outside prose"); };
                assert!(item.list.is_some() && sibling.list.is_some() && outside.list.is_none());
                assert_eq!(markdown_item_table_style(table), Some((indent.len(), false)));
                assert!(table.rows[0].header && !table.rows[1].header);
                let cells = |row: usize| table.rows[row].cells.iter().map(|cell| {
                    let Block::Paragraph(p) = &cell.blocks[0] else { panic!() };
                    let text: String = p.runs.iter().filter_map(|run| match &run.kind {
                        FlowRunKind::Text(text) => Some(text.as_str()),
                        _ => None,
                    }).collect();
                    (text, p.direct.align)
                }).collect::<Vec<_>>();
                for (row, expected) in [["Label", "Status", "Count"], ["A | B", "Ready", "42"]].into_iter().enumerate() {
                    let cells = cells(row);
                    assert_eq!(cells.iter().map(|(text, _)| text.as_str()).collect::<Vec<_>>(), expected);
                    assert_eq!(cells.iter().map(|(_, align)| *align).collect::<Vec<_>>(),
                        [Some(FlowAlign::Left), Some(FlowAlign::Center), Some(FlowAlign::Right)]);
                }
            };
            let opened = open_markdown(source.as_bytes().to_vec()).unwrap();
            check(&opened.presentation);
            let saved = export_presentation_to_markdown(&opened.presentation).unwrap();
            assert!(saved.contains(&format!("\n\n{indent}| Label | Status | Count |\n{indent}| :--- | :---: | ---: |")), "{saved}");
            assert!(saved.contains(&format!("\n\n{next} Publish\n\nOutside.")), "{saved}");
            let reopened = open_markdown(saved.as_bytes().to_vec()).unwrap();
            check(&reopened.presentation);
            assert_eq!(export_presentation_to_markdown(&reopened.presentation).unwrap(), saved);
            let docx = import_markdown_to_docx_bytes(source.as_bytes()).unwrap();
            check(&crate::read(&docx).unwrap());
            assert_eq!(export_docx_to_markdown(&docx).unwrap(), saved);
        }
    }

    #[test]
    fn gfm_table_can_be_the_first_content_of_a_list_item() {
        let source = "- | Name | Count |\n  | :--- | ---: |\n  | A | 42 |\n\n- Next\n";
        let docx = import_markdown_to_docx_bytes(source.as_bytes()).unwrap();
        let saved = export_docx_to_markdown(&docx).unwrap();
        assert!(saved.starts_with("- \n  | Name | Count |\n  | :--- | ---: |"), "{saved}");
        let reopened = open_markdown(saved.as_bytes().to_vec()).unwrap();
        let flow = reopened.presentation.flow.as_deref().unwrap();
        assert!(matches!(flow.body.as_slice(), [Block::Paragraph(item), Block::Table(table), Block::Paragraph(next)]
            if item.list.is_some() && next.list.is_some() && markdown_item_table_style(table) == Some((2, true))));
        assert_eq!(export_presentation_to_markdown(&reopened.presentation).unwrap(), saved);
    }

    #[test]
    fn markdown_list_item_quotes_keep_paragraphs_and_html_through_docx() {
        let source = concat!(
            "10. First step\n\n",
            "    > First paragraph.\n    >\n",
            "    > <details open>\n    >   <summary data-name=\"step\">Evidence</summary>\n    > </details>\n    >\n",
            "    > > Inner paragraph.\n    > >\n",
            "    > > <div class=\"note\">Inner &amp; detail</div>\n    >\n",
            "    > Back to the outer quote.\n\n",
            "11. Next step\n\n",
            "Outside.\n",
        );
        let opened = open_markdown(source.as_bytes().to_vec()).unwrap();
        let saved = export_presentation_to_markdown(&opened.presentation).unwrap();
        assert_eq!(saved, source);
        let reopened = open_markdown(saved.as_bytes().to_vec()).unwrap();
        assert_eq!(export_presentation_to_markdown(&reopened.presentation).unwrap(), source);
        let docx = import_markdown_to_docx_bytes(source.as_bytes()).unwrap();
        assert_eq!(export_docx_to_markdown(&docx).unwrap(), source);
    }

    #[test]
    fn markdown_preserves_empty_quotes_tabs_and_fence_languages_through_docx() {
        for (source, canonical) in [
            (">\n", ">\n"),
            (">\n>  \n> \n", ">\n"),
            (">\t\tfoo\n", "> ```\n>   foo\n> ```\n"),
            (">     \tfoo\n", "> ```\n> \tfoo\n> ```\n"),
            ("```m&#101;rmaid\nordinary text\n```\n", "```&#109;ermaid\nordinary text\n```\n"),
            ("``` f&ouml;&ouml;\nfoo\n```\n", "```föö\nfoo\n```\n"),
        ] {
            let opened = open_markdown(source.as_bytes().to_vec()).unwrap();
            let saved = export_presentation_to_markdown(&opened.presentation).unwrap();
            assert_eq!(saved, canonical, "{source}");
            let reopened = open_markdown(saved.into_bytes()).unwrap();
            assert_eq!(export_presentation_to_markdown(&reopened.presentation).unwrap(), canonical, "{source}");
            let docx = import_markdown_to_docx_bytes(source.as_bytes()).unwrap();
            assert_eq!(export_docx_to_markdown(&docx).unwrap(), canonical, "{source}");
        }
    }

    #[test]
    fn markdown_headings_and_rules_keep_their_boundaries_through_docx() {
        for (source, canonical) in [
            ("Foo\n    ***\n", "Foo ***\n"),
            ("foo\n    # bar\n", "foo # bar\n"),
            ("Foo\n    ---\n", "Foo ---\n"),
            ("> foo\nbar\n===\n", "> foo bar \\===\n"),
            ("---\nFoo\n---\nBar\n---\nBaz\n", "---\n\n## Foo\n\n## Bar\n\nBaz\n"),
            ("---\n---\n", "---\n\n---\n"),
            ("---\ntitle: Document\nlang: ja\nvfm:\n  theme: print\n---\n\n# Body\n",
             "---\ntitle: Document\nlang: ja\nvfm:\n  theme: print\n---\n\n# Body\n"),
            ("---\ntype: Metric\ntitle: Sample\ntags: [one, two]\nmetadata:\n  value: 42\n---\n\nBody.\n",
             "---\ntype: Metric\ntitle: Sample\ntags: [one, two]\nmetadata:\n  value: 42\n---\n\nBody.\n"),
        ] {
            let opened = open_markdown(source.as_bytes().to_vec()).unwrap();
            let saved = export_presentation_to_markdown(&opened.presentation).unwrap();
            assert_eq!(saved, canonical, "{source}");
            let reopened = open_markdown(saved.into_bytes()).unwrap();
            assert_eq!(export_presentation_to_markdown(&reopened.presentation).unwrap(), canonical, "{source}");
            let docx = import_markdown_to_docx_bytes(source.as_bytes()).unwrap();
            assert_eq!(export_docx_to_markdown(&docx).unwrap(), canonical, "{source}");
        }
    }

    #[test]
    fn markdown_preserves_html_source_layout_through_docx() {
        for source in [
            "<aside data-info=\"x\">\n    <span>text</span>\n</aside>\n",
            "<Warning>\n*literal*\n</Warning>\n",
            "<style\n  type=\"text/css\">\n.note { color: red; }\n\n.note strong { color: blue; }\n</style>\nText after.\n",
            "<?example\n\n  preserve this line\n\n?>\nText after.\n",
            "<![CDATA[\n  some < and > characters\n]]>\nText after.\n",
            "Text <a href=\"foo\\\n  bar\">link</a> after.\n",
            "Text <!-- keep this\n  indentation --> after.\n",
            "<table><tr><td>\n<pre>\n**literal**\n\n_world_.\n</pre>\n</td></tr></table>\n",
            "> > <style>p { color: red; }</style>\n> > Text after.\n",
            "- First\n\n  <details data-mode=\"open\">\n    <summary>Title</summary>\n  </details>\n\n- Second\n",
        ] {
            let opened = open_markdown(source.as_bytes().to_vec()).unwrap();
            let saved = export_presentation_to_markdown(&opened.presentation).unwrap();
            assert_eq!(saved, source, "{source}");
            let reopened = open_markdown(saved.into_bytes()).unwrap();
            assert_eq!(export_presentation_to_markdown(&reopened.presentation).unwrap(), source, "{source}");
            let docx = import_markdown_to_docx_bytes(source.as_bytes()).unwrap();
            assert_eq!(export_docx_to_markdown(&docx).unwrap(), source, "{source}");
        }
    }

    #[test]
    fn markdown_preserves_empty_links_and_unavailable_images_through_docx() {
        for source in [
            "[](./target.md)\n",
            "[]()\n",
            "[](/url)[](/url)\n",
            "![](/missing.png)\n",
            "[![moon](missing.png)](/uri)\n",
            "[foo [bar](/uri)](/uri)\n",
            "[foo *[bar [baz](/uri)](/uri)*](/uri)\n",
            "![[[foo](uri1)](uri2)](uri3)\n",
            "![foo ![bar](/url)](/url2)\n",
        ] {
            let opened = open_markdown(source.as_bytes().to_vec()).unwrap();
            let saved = export_presentation_to_markdown(&opened.presentation).unwrap();
            assert_eq!(saved, source);
            let reopened = open_markdown(saved.into_bytes()).unwrap();
            assert_eq!(export_presentation_to_markdown(&reopened.presentation).unwrap(), source);
            let docx = import_markdown_to_docx_bytes(source.as_bytes()).unwrap();
            assert_eq!(export_docx_to_markdown(&docx).unwrap(), source);
        }
    }

    #[test]
    fn markdown_link_destinations_and_definitions_preserve_their_boundaries() {
        for (source, canonical) in [
            ("[link](</my uri>)\n", "[link](</my uri>)\n"),
            ("[a](<b)c>)\n", "[a](<b)c>)\n"),
            ("[x](a\\&copy;)\n", "[x](<a&amp;copy;>)\n"),
            ("[link](foo\\(and\\(bar\\))\n", "[link](<foo(and(bar)>)\n"),
            ("[link](foo\\)\\:)\n", "[link](<foo):>)\n"),
            ("[\nfoo\n]: /url\nbar\n", "[\nfoo\n]: /url\n\nbar\n"),
            ("[foo]: /url\n\"title\" ok\n", "[foo]: /url\n\n\"title\" ok\n"),
        ] {
            let opened = open_markdown(source.as_bytes().to_vec()).unwrap();
            let saved = export_presentation_to_markdown(&opened.presentation).unwrap();
            assert_eq!(saved, canonical);
            let reopened = open_markdown(saved.into_bytes()).unwrap();
            assert_eq!(export_presentation_to_markdown(&reopened.presentation).unwrap(), canonical);
            let docx = import_markdown_to_docx_bytes(source.as_bytes()).unwrap();
            assert_eq!(export_docx_to_markdown(&docx).unwrap(), canonical);
        }
    }

    #[test]
    fn markdown_image_title_does_not_fill_empty_alt_on_docx_round_trip() {
        let data = encode_base64(include_bytes!("../../../ibis-emf/tests/fixtures/shapes.emf"));
        let source = format!(r#"![](data:image/x-emf;base64,{data} "集計表")"#);
        let opened = open_markdown(source.as_bytes().to_vec()).unwrap();
        let saved = export_presentation_to_markdown(&opened.presentation).unwrap();
        assert!(saved.starts_with("![]("));
        let docx = import_markdown_to_docx_bytes(source.as_bytes()).unwrap();
        let docx_document = crate::read_docx(&docx).unwrap();
        let flow = docx_document.flow.as_deref().unwrap();
        let Block::Paragraph(paragraph) = &flow.body[0] else { panic!("expected picture paragraph") };
        assert!(matches!(&paragraph.runs[0].kind, FlowRunKind::Picture { look, .. }
            if look.alt_text.description.is_empty() && look.alt_text.title == "集計表"));
        assert_eq!(export_docx_to_markdown(&docx).unwrap(), saved);
        let reopened = open_markdown(saved.as_bytes().to_vec()).unwrap();
        assert_eq!(export_presentation_to_markdown(&reopened.presentation).unwrap(), saved);
    }

    #[test]
    fn markdown_code_spans_keep_ticks_spaces_and_line_endings_through_docx() {
        for (source, canonical, text) in [
            ("` `` `\n", "``` `` ```\n", "``"),
            ("`  ``  `\n", "```  ``  ```\n", " `` "),
            ("``\nfoo \n``\n", "`foo `\n", "foo "),
            ("` foo `` bar `\n", "```foo `` bar```\n", "foo `` bar"),
            ("```foo``\n", "\\`\\`\\`foo\\`\\`\n", "```foo``"),
            ("`foo``bar``\n", "\\`foo`bar`\n", "`foobar"),
            ("[not a `link](/foo`)\n", "[not a `link](/foo`)\n", "[not a link](/foo)"),
            ("[foo`](/uri)`\n", "[foo`](/uri)`\n", "[foo](/uri)"),
            ("<a href=\"`\">`\n", "<a href=\"`\">\\`\n", "<a href=\"`\">`"),
            ("<https://foo.bar.`baz>`\n", "<https://foo.bar.`baz>\\`\n", "<https://foo.bar.`baz>`"),
            ("`code\\\nspan`\n", "`code\\ span`\n", "code\\ span"),
        ] {
            let opened = open_markdown(source.as_bytes().to_vec()).unwrap();
            let flow = opened.presentation.flow.as_deref().unwrap();
            assert!(matches!(&flow.body[0], Block::Paragraph(p) if p.text() == text), "{source}");
            let saved = export_presentation_to_markdown(&opened.presentation).unwrap();
            assert_eq!(saved, canonical, "{source}");
            let reopened = open_markdown(saved.into_bytes()).unwrap();
            assert_eq!(export_presentation_to_markdown(&reopened.presentation).unwrap(), canonical, "{source}");
            let docx = import_markdown_to_docx_bytes(source.as_bytes()).unwrap();
            assert_eq!(export_docx_to_markdown(&docx).unwrap(), canonical, "{source}");
        }
    }

    #[test]
    fn markdown_keeps_emphasis_and_hyperlinks_across_run_boundaries() {
        for (source, expected) in [
            ("*foo **bar** baz*\n", "*foo **bar** baz*\n"),
            ("**foo *bar* baz**\n", "**foo *bar* baz**\n"),
            ("***foo* bar**\n", "***foo* bar**\n"),
            ("*(*foo*)*\n", "*(*foo*)*\n"),
            ("_*foo*_\n", "_*foo*_\n"),
            ("*foo [*bar*](/url)*\n", "*foo [*bar*](/url)*\n"),
            ("**foo [*bar*](/url)**\n", "**foo [*bar*](/url)**\n"),
            ("[link *foo **bar** `#`*](/uri)\n", "[link *foo **bar** `#`*](/uri)\n"),
            ("[link *foo **bar** `#`*][ref]\n\n[ref]: /uri\n", "[link *foo **bar** `#`*](/uri)\n"),
            ("[one](/uri)[two](/uri)\n", "[one](/uri)[two](/uri)\n"),
            ("[\\[label](/uri)\n", "[\\[label](/uri)\n"),
        ] {
            let opened = open_markdown(source.as_bytes().to_vec()).unwrap();
            let saved = export_presentation_to_markdown(&opened.presentation).unwrap();
            assert_eq!(saved, expected, "{source}");
            let reopened = open_markdown(saved.into_bytes()).unwrap();
            assert_eq!(export_presentation_to_markdown(&reopened.presentation).unwrap(), expected, "{source}");
            let docx = import_markdown_to_docx_bytes(source.as_bytes()).unwrap();
            assert_eq!(export_docx_to_markdown(&docx).unwrap(), expected, "{source}");
        }
    }

    #[test]
    fn markdown_preserves_escaped_punctuation_through_docx() {
        for (source, text) in [
            ("\\## literal heading\n", "## literal heading"),
            ("\\[ref]\n\n[ref]: /url\n", "[ref]"),
            ("\\{{form:example}}\n", "{{form:example}}"),
            ("# foo *bar* \\*baz\\*\n", "foo bar *baz*"),
            ("*a \\* b*\n", "a * b"),
            ("\\\\*emphasis*\n", "\\emphasis"),
        ] {
            let opened = open_markdown(source.as_bytes().to_vec()).unwrap();
            let flow = opened.presentation.flow.as_deref().unwrap();
            assert!(matches!(&flow.body[0], Block::Paragraph(p) if p.text() == text), "{source}");
            let saved = export_presentation_to_markdown(&opened.presentation).unwrap();
            assert_eq!(saved, source);
            let reopened = open_markdown(saved.into_bytes()).unwrap();
            assert_eq!(export_presentation_to_markdown(&reopened.presentation).unwrap(), source);
            let docx = import_markdown_to_docx_bytes(source.as_bytes()).unwrap();
            assert_eq!(export_docx_to_markdown(&docx).unwrap(), source);
        }
    }

    #[test]
    fn markdown_lists_preserve_indentation_and_inner_block_boundaries() {
        for (source, canonical) in [
            ("  10.  foo\n\n           bar\n", Some("  10.  foo\n\n       ```\n       bar\n       ```\n")),
            ("- foo\n - bar\n  - baz\n   - boo\n", None),
            ("- # Foo\n- Bar\n  ---\n  baz\n", Some("- # Foo\n- ## Bar\n  baz\n")),
            ("- a\n - b\n  - c\n   - d\n  - e\n - f\n- g\n", None),
            ("- a\n - b\n  - c\n   - d\n    - e\n", None),
            ("- a\n- b\n\n  [ref]: /url\n- d\n", None),
            ("- a\n  - b\n\n    c\n- d\n", None),
            ("- a\n  > b\n  ```\n  c\n  ```\n- d\n", None),
        ] {
            let expected = canonical.unwrap_or(source);
            let opened = open_markdown(source.as_bytes().to_vec()).unwrap();
            let saved = export_presentation_to_markdown(&opened.presentation).unwrap();
            assert_eq!(saved, expected, "{source}");
            let reopened = open_markdown(saved.into_bytes()).unwrap();
            assert_eq!(export_presentation_to_markdown(&reopened.presentation).unwrap(), expected, "{source}");
            let docx = import_markdown_to_docx_bytes(source.as_bytes()).unwrap();
            assert_eq!(export_docx_to_markdown(&docx).unwrap(), expected, "{source}");
        }
    }

    #[test]
    fn markdown_lists_keep_empty_items_zero_starts_and_marker_boundaries() {
        for (source, expected) in [
            ("0. Zero\n1. One\n", "0. Zero\n1. One\n"),
            ("- first\n-\n- last\n", "- first\n- \n- last\n"),
            ("1. first\n2.\n3. last\n", "1. first\n2. \n1. last\n"),
            ("- first\n- second\n+ separate\n", "- first\n- second\n+ separate\n"),
            ("1. first\n2. second\n3) separate\n", "1. first\n1. second\n3) separate\n"),
            ("1) first\n8. second\n", "1) first\n8. second\n"),
            ("* first\n*\n\n* last\n", "* first\n* \n\n* last\n"),
            (
                "-\n  foo\n-\n  ```\n  bar\n  ```\n-\n      baz\n",
                "- foo\n- ```\n  bar\n  ```\n- ```\n  baz\n  ```\n",
            ),
            ("1234567890. ordinary paragraph\n", "1234567890. ordinary paragraph\n"),
        ] {
            let opened = open_markdown(source.as_bytes().to_vec()).unwrap();
            let saved = export_presentation_to_markdown(&opened.presentation).unwrap();
            assert_eq!(saved, expected);
            let reopened = open_markdown(saved.into_bytes()).unwrap();
            assert_eq!(export_presentation_to_markdown(&reopened.presentation).unwrap(), expected);
            let docx = import_markdown_to_docx_bytes(source.as_bytes()).unwrap();
            assert_eq!(export_docx_to_markdown(&docx).unwrap(), expected);
        }
    }

    #[test]
    fn markdown_list_item_body_keeps_its_blocks_through_docx() {
        for (source, expected) in [
            (
                "- a\n- ```\n  b\n\n\n  ```\n- c\n",
                "- a\n- ```\n  b\n\n\n  ```\n- c\n",
            ),
            (
                "1. ```sh\n   foo\n   ```\n\n   bar\n",
                "1. ```sh\n   foo\n   ```\n\n   bar\n",
            ),
            (
                "1.  A paragraph\n    with two lines.\n\n        indented code\n\n    > A block quote.\n",
                "1.  A paragraph with two lines.\n\n    ```\n    indented code\n    ```\n\n    > A block quote.\n",
            ),
        ] {
            let opened = open_markdown(source.as_bytes().to_vec()).unwrap();
            let saved = export_presentation_to_markdown(&opened.presentation).unwrap();
            assert_eq!(saved, expected);
            let reopened = open_markdown(saved.into_bytes()).unwrap();
            assert_eq!(export_presentation_to_markdown(&reopened.presentation).unwrap(), expected);
            let docx = import_markdown_to_docx_bytes(source.as_bytes()).unwrap();
            assert_eq!(export_docx_to_markdown(&docx).unwrap(), expected);
        }
    }

    #[test]
    fn markdown_list_items_can_start_with_a_quote() {
        for source in [
            "3. > First quoted paragraph.\n   >\n   > Second quoted paragraph.\n\n4. Next item\n",
            "> 3. > First quoted paragraph.\n>    >\n>    > Second quoted paragraph.\n>\n> 4. Next item\n",
        ] {
            let docx = import_markdown_to_docx_bytes(source.as_bytes()).unwrap();
            let result = export_docx_to_markdown(&docx).unwrap();
            assert_eq!(result, source);
            let reopened = open_markdown(result.as_bytes().to_vec()).unwrap();
            assert_eq!(export_presentation_to_markdown(&reopened.presentation).unwrap(), source);
        }
    }

    #[test]
    fn markdown_quoted_lists_preserve_numbers_and_nesting_through_docx() {
        let source = concat!(
            "> Steps.\n>\n",
            "> 10. First\n",
            ">     - Inner bullet\n>\n",
            ">       7) Inner numbered item\n",
            ">       8) Next number\n",
            "> 11. Second\n>\n",
            "> - Separate bullet\n",
            ">   - Nested bullet\n",
            "> - Last bullet\n\n",
            "Outside.\n",
        );
        let check = |presentation: &Presentation| {
            let flow = presentation.flow.as_deref().unwrap();
            let labels = ibis_doc_model::flow::list_labels(flow);
            let items: Vec<_> = ibis_doc_model::flow_command::all_paragraphs(flow).into_iter()
                .filter_map(|p| p.list.map(|l| (l.level, labels[&p.id].as_str()))).collect();
            assert_eq!(items.iter().map(|(level, _)| *level).collect::<Vec<_>>(), [0, 1, 2, 2, 0, 0, 1, 0]);
            assert_eq!(items.iter().filter(|(_, label)| label.ends_with('.')).map(|(_, label)| *label).collect::<Vec<_>>(),
                ["10.", "7.", "8.", "11."]);
        };

        let opened = open_markdown(source.as_bytes().to_vec()).unwrap();
        check(&opened.presentation);
        let saved = export_presentation_to_markdown(&opened.presentation).unwrap();
        assert_eq!(saved, source);
        let reopened = open_markdown(saved.as_bytes().to_vec()).unwrap();
        check(&reopened.presentation);
        let docx = import_markdown_to_docx_bytes(source.as_bytes()).unwrap();
        check(&crate::read(&docx).unwrap());
        assert_eq!(export_docx_to_markdown(&docx).unwrap(), source);
    }

    #[test]
    fn markdown_nested_quotes_keep_paragraphs_and_html_at_the_same_depth() {
        let source = concat!(
            "> Outer paragraph.\n>\n",
            "> > First inner paragraph.\n> >\n",
            "> > <details open>\n> >   <summary data-name=\"group\">Inner &amp; detail</summary>\n> > </details>\n> >\n",
            "> > > Deep paragraph.\n> >\n",
            "> > Second inner paragraph.\n>\n",
            "> Back outside the inner quote.\n>\n",
            "> > Separate inner quote.\n\n",
            "Outside every quote.\n",
        );
        let opened = open_markdown(source.as_bytes().to_vec()).unwrap();
        let markdown = export_presentation_to_markdown(&opened.presentation).unwrap();
        assert_eq!(markdown, source);
        let reopened = open_markdown(markdown.as_bytes().to_vec()).unwrap();
        assert_eq!(export_presentation_to_markdown(&reopened.presentation).unwrap(), source);
        let docx = import_markdown_to_docx_bytes(source.as_bytes()).unwrap();
        assert_eq!(export_docx_to_markdown(&docx).unwrap(), source);
    }

    #[test]
    fn markdown_html_blocks_stay_inside_quotes_and_list_items() {
        let source = concat!(
            "> **Quoted**.\n>\n",
            "> <details open>\n>   <summary data-name=\"FY\">FY &amp; Q1</summary>\n> </details>\n>\n",
            "> Still quoted.\n\n",
            "10. First step\n\n",
            "    <table class=\"results\">\n    	<tr><td>Ready &amp; verified</td></tr>\n    </table>\n\n",
            "    Keep this in step ten.\n\n",
            "11. Next\n\nOutside.\n\n",
            "- <div id=\"first\">\n    Markup *remains literal*.\n  </div>\n- Another item\n",

        );
        let opened = open_markdown(source.as_bytes().to_vec()).unwrap();
        let markdown = export_presentation_to_markdown(&opened.presentation).unwrap();
        assert_eq!(markdown, source);
        let reopened = open_markdown(markdown.as_bytes().to_vec()).unwrap();
        assert_eq!(export_presentation_to_markdown(&reopened.presentation).unwrap(), source);
        let docx = import_markdown_to_docx_bytes(source.as_bytes()).unwrap();
        assert_eq!(export_docx_to_markdown(&docx).unwrap(), source);
    }

    #[test]
    fn markdown_html_blocks_preserve_source_through_markdown_and_docx() {
        let source = concat!(
            "Before.\n\n",
            "<details open>\n  <summary>FY &amp; Q1</summary>\n  <p>Keep *literal* and &lt;markup&gt;.</p>\n</details>\n\n",
            "<table>\n  <tr><th>Phase</th><th>Result</th></tr>\n  <tr><td>1</td><td>Ready</td></tr>\n</table>\n\n",
            "<pre>alpha\n\n  beta\t&amp; gamma  \n</pre>\n\n",
            "<!-- internal note\n     retain indentation -->\n\n",
            "After **bold**.\n",
        );
        let opened = open_markdown(source.as_bytes().to_vec()).unwrap();
        let flow = opened.presentation.flow.as_deref().unwrap();
        assert_eq!(flow.body.iter().filter(|block| matches!(block, Block::Paragraph(p)
            if p.style.as_deref() == Some(MARKDOWN_HTML_BLOCK_STYLE))).count(), 4);
        let html = crate::docx_convert::export_docx_to_html(&opened.presentation).unwrap();
        let html = String::from_utf8(html).unwrap();
        assert!(html.contains("&lt;details open&gt;"), "{html}");
        assert!(!html.contains("<details open>"), "{html}");
        let saved = export_presentation_to_markdown(&opened.presentation).unwrap();
        assert_eq!(saved, source);
        let reopened = open_markdown(saved.as_bytes().to_vec()).unwrap();
        assert_eq!(export_presentation_to_markdown(&reopened.presentation).unwrap(), source);
        let docx = import_markdown_to_docx_bytes(source.as_bytes()).unwrap();
        assert_eq!(export_docx_to_markdown(&docx).unwrap(), source);
    }

    #[test]
    fn markdown_reference_images_preserve_bytes_alt_text_and_title() {
        let encoded = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+/a5sAAAAASUVORK5CYII=";
        let image_bytes = decode_base64(encoded).unwrap();
        let source = format!(
            "![# 図 **A** &amp; B][Diagram]\n\n![Diagram][]\n\n![diagram]\n\n[diagram]: data:image/png;base64,{encoded} 'Summary \"Q1\"'\n"
        );
        let check = |presentation: &Presentation| {
            let flow = presentation.flow.as_deref().unwrap();
            let pictures: Vec<_> = ibis_doc_model::flow_command::all_paragraphs(flow).into_iter()
                .flat_map(|paragraph| &paragraph.runs)
                .filter_map(|run| match &run.kind {
                    FlowRunKind::Picture { media, look, .. } => Some((media, &look.alt_text)),
                    _ => None,
                }).collect();
            assert_eq!(pictures.len(), 3);
            for ((id, alt), expected) in pictures.into_iter().zip(["# 図 A & B", "Diagram", "diagram"]) {
                assert_eq!(alt.description, expected);
                assert_eq!(alt.title, "Summary \"Q1\"");
                let image = presentation.media.iter().find(|entry| entry.id == *id).unwrap();
                assert_eq!(image.format, MediaFormat::Png);
                assert_eq!(image.data.as_ref(), image_bytes.as_slice());
            }
        };

        let opened = open_markdown(source.as_bytes().to_vec()).unwrap();
        check(&opened.presentation);
        let saved = export_presentation_to_markdown(&opened.presentation).unwrap();
        assert_eq!(saved.matches("data:image/png;base64,").count(), 3);
        assert!(!saved.contains("[diagram]:") && !saved.contains("}[]"), "{saved}");
        check(&open_markdown(saved.as_bytes().to_vec()).unwrap().presentation);

        let docx = import_markdown_to_docx_bytes(source.as_bytes()).unwrap();
        check(&crate::read(&docx).unwrap());
        assert_eq!(export_docx_to_markdown(&docx).unwrap(), saved);
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn markdown_embeds_relative_reference_images_on_save() {
        let dir = tempfile::tempdir().unwrap();
        let original = include_bytes!("../../../ibis-emf/tests/fixtures/shapes.emf");
        std::fs::write(dir.path().join("local diagram.emf"), original).unwrap();
        let source = b"![Local figure][image]\n\n[image]: <local diagram.emf> \"Local title\"\n";
        let opened = open_markdown_with_base_dir(source.to_vec(), Some(dir.path())).unwrap();
        let saved = export_presentation_to_markdown(&opened.presentation).unwrap();
        assert!(saved.contains("![Local figure](data:image/x-emf;base64,"), "{saved}");
        assert!(!saved.contains("local diagram.emf"), "{saved}");
        let docx = import_markdown_to_docx_bytes(saved.as_bytes()).unwrap();
        let reopened = crate::read(&docx).unwrap();
        assert!(reopened.media.iter().any(|media| media.format == MediaFormat::Emf && media.data.as_ref() == original));
        assert_eq!(export_docx_to_markdown(&docx).unwrap(), saved);
    }

    #[test]
    fn markdown_keeps_unavailable_reference_image_source() {
        let source = "![Unavailable][image]\n\n[image]: https://example.com/image.png \"Original title\"\n";
        let opened = open_markdown(source.as_bytes().to_vec()).unwrap();
        assert!(opened.presentation.media.is_empty());
        assert_eq!(export_presentation_to_markdown(&opened.presentation).unwrap(), source);
    }

    #[test]
    fn docx_markdown_retains_picture_alt_text_and_decorative_status() {
        let data = encode_base64(include_bytes!("../../../ibis-emf/tests/fixtures/shapes.emf"));
        let description = "内訳 ](参考) [第1期] | &#93; & 確定\n次の行";
        let title = "集計表";
        let md = format!(
            "![{}](data:image/x-emf;base64,{data}){{docx-title={}}}\n\n\
             ![タイトルのみ](data:image/x-emf;base64,{data}){{docx-alt=title}}\n\n\
             ![](data:image/x-emf;base64,{data}){{docx-decorative=true}}",
            encode_picture_label(description), encode_base64(title.as_bytes()),
        );
        let docx = import_markdown_to_docx_bytes(md.as_bytes()).unwrap();
        let markdown = export_docx_to_markdown(&docx).unwrap();
        assert!(markdown.contains(&format!("![{}](", encode_picture_label(description))));
        let rebuilt = crate::read(&import_markdown_to_docx_bytes(markdown.as_bytes()).unwrap()).unwrap();
        let flow = rebuilt.flow.as_ref().unwrap();
        let looks = ibis_doc_model::flow_command::all_paragraphs(flow).into_iter()
            .flat_map(|p| &p.runs)
            .filter_map(|run| match &run.kind {
                FlowRunKind::Picture { look, .. } => Some(look),
                _ => None,
            }).collect::<Vec<_>>();
        assert_eq!(looks.len(), 3);
        assert_eq!(looks[0].alt_text.title, title);
        assert_eq!(looks[0].alt_text.description, description);
        assert_eq!(looks[1].alt_text.title, "タイトルのみ");
        assert!(looks[1].alt_text.description.is_empty());
        assert!(looks[2].decorative);
    }

    #[test]
    fn markdown_picture_mime_matches_tiff_and_webp() {
        for (format, mime) in [(MediaFormat::Tiff, "tiff"), (MediaFormat::Webp, "webp")] {
            let data = b"unchanged bytes";
            let mut presentation = Presentation::default();
            let id = presentation.add_media(format, data.to_vec());
            let markdown = serialize_picture(&presentation.media, id, EmuSize::new(36000, 36000), &Default::default(), false);
            let uri = markdown.strip_prefix("![](").unwrap().split_once(')').unwrap().0;
            assert!(uri.starts_with(&format!("data:image/{mime};base64,")));
            assert_eq!(decode_data_uri_image(uri), Some((format, data.to_vec())));
        }
    }

    #[test]
    fn office_markdown_round_trip_preserves_metafile_bytes() {
        for (format, mime, original) in [
            (MediaFormat::Emf, "x-emf", include_bytes!("../../../ibis-emf/tests/fixtures/shapes.emf").as_slice()),
            (MediaFormat::Wmf, "x-wmf", include_bytes!("../../../ibis-emf/tests/fixtures/shapes.wmf").as_slice()),
        ] {
            let snippet = format!(
                "![drawing](data:image/{mime};base64,{}){{width=40mm height=30mm}}\n",
                encode_base64(original)
            );
            for compile in [import_markdown_to_docx_bytes, import_markdown_to_pptx_bytes] {
                let package = compile(snippet.as_bytes()).unwrap();
                let opened = crate::open(package).unwrap();
                let markdown = export_presentation_to_markdown(&opened.presentation).unwrap();
                assert!(markdown.contains(&format!("data:image/{mime};base64,")));
                let rebuilt = crate::open(compile(markdown.as_bytes()).unwrap()).unwrap();
                assert!(rebuilt.presentation.media.iter().any(|media| {
                    media.format == format && media.data.as_ref() == original
                }));
            }
        }
    }

    #[test]
    fn nested_table_round_trips_with_surrounding_text_and_combined_cells() {
        let input = br"| Category | Details |
| --- | --- |
| Domestic | Before<br><!-- nested-table: \| Group &amp; type &lt; 2 &lt;!-- colspan:2 --&gt; \| \|<br>\| --- \| --- \|<br>\| X\\\|Y \| 12&lt;br&gt;8 \| --><br>After |
";
        let docx = import_markdown_to_docx_bytes(input).unwrap();
        let exported = export_docx_to_markdown(&docx).unwrap();
        let rebuilt = import_markdown_to_docx_bytes(exported.as_bytes()).unwrap();
        assert_eq!(export_docx_to_markdown(&rebuilt).unwrap(), exported);

        let presentation = crate::read(&rebuilt).unwrap();
        let Block::Table(outer) = &presentation.flow.as_ref().unwrap().body[0] else {
            panic!("expected an outer table");
        };
        let [Block::Paragraph(before), Block::Table(inner), Block::Paragraph(after)] =
            outer.rows[1].cells[1].blocks.as_slice()
        else {
            panic!("expected a nested table between two paragraphs");
        };
        assert_eq!(before.text(), "Before");
        assert_eq!(after.text(), "After");
        assert_eq!(inner.rows[0].cells[0].span, 2);
        assert!(matches!(&inner.rows[0].cells[0].blocks[0], Block::Paragraph(p) if p.text() == "Group & type < 2"));
        assert!(matches!(&inner.rows[1].cells[0].blocks[0], Block::Paragraph(p) if p.text() == "X|Y"));
        assert!(matches!(&inner.rows[1].cells[1].blocks[0], Block::Paragraph(p)
            if p.runs.iter().any(|r| matches!(r.kind, FlowRunKind::LineBreak))));
    }

    #[test]
    fn vertical_table_merges_round_trip_and_keep_occupied_cells() {
        let markdown = b"| Group | Type | Count |
| --- | --- | --- |
| Domestic <!-- colspan:2 --> <!-- vmerge:start --> | | 12 |
| <!-- colspan:2 --> <!-- vmerge:continue --> | | 8 |
| <!-- vmerge:continue --> | Width mismatch | 3 |
| Keep <!-- vmerge:start --> | Other | 4 |
| Occupied <!-- vmerge:continue --> | Other | 5 |
| <!-- vmerge:continue --> | Orphan | 6 |
";
        let docx = import_markdown_to_docx_bytes(markdown).unwrap();
        let exported = export_docx_to_markdown(&docx).unwrap();
        assert!(exported.contains("<!-- colspan:2 --> <!-- vmerge:continue -->"));
        assert!(exported.contains("| Occupied |"));
        let rebuilt = import_markdown_to_docx_bytes(exported.as_bytes()).unwrap();
        assert_eq!(export_docx_to_markdown(&rebuilt).unwrap(), exported);

        let presentation = crate::read(&rebuilt).unwrap();
        let Block::Table(table) = &presentation.flow.as_ref().unwrap().body[0] else {
            panic!("expected a table");
        };
        let merges: Vec<_> = table.rows.iter().map(|row| {
            let cell = &row.cells[0];
            (cell.span, cell.merge)
        }).collect();
        assert_eq!(merges, [
            (1, VerticalMerge::None),
            (2, VerticalMerge::Start),
            (2, VerticalMerge::Continue),
            (1, VerticalMerge::None),
            (1, VerticalMerge::Start),
            (1, VerticalMerge::None),
            (1, VerticalMerge::None),
        ]);
    }

    #[test]
    fn horizontal_table_merge_round_trips_through_docx() {
        let input = b"| Group <!-- colspan:2 --> | | Total |
| :---: | --- | ---: |
| A | B | 2 |
| Keep <!-- colspan:2 --> | Occupied | 3 |
";
        let original = import_markdown_to_docx_bytes(input).unwrap();
        let markdown = export_docx_to_markdown(&original).unwrap();
        assert!(markdown.contains("<!-- colspan:2 --> |  |"));
        let rebuilt = import_markdown_to_docx_bytes(markdown.as_bytes()).unwrap();
        let presentation = crate::read(&rebuilt).unwrap();
        let Block::Table(table) = &presentation.flow.as_ref().unwrap().body[0] else {
            panic!("expected a table");
        };
        assert_eq!(table.columns.len(), 3);
        let spans = |row: usize| table.rows[row].cells.iter().map(|cell| cell.span).collect::<Vec<_>>();
        assert_eq!(spans(0), [2, 1]);
        assert_eq!(spans(1), [1, 1, 1]);
        assert_eq!(spans(2), [1, 1, 1]);
        assert!(matches!(&table.rows[2].cells[1].blocks[0], Block::Paragraph(p) if p.text() == "Occupied"));

        let slide = flow_table_to_slide_table(table, 6 * EMU_PER_INCH, None);
        assert_eq!(slide.rows[0].cells.len(), 3);
        assert_eq!(slide.rows[0].cells[0].column_span, 2);
        assert!(slide.rows[0].cells[1].merged);
        assert!(!slide.rows[0].cells[2].merged);
    }

    #[test]
    fn bibliography_marker_round_trips_with_surrounding_paragraphs() {
        let input = "Before.\n::: bibliography 1041\nAfter.\n\n::: bibliography\n";
        let docx = import_markdown_to_docx_bytes(input.as_bytes()).unwrap();
        let markdown = export_docx_to_markdown(&docx).unwrap();
        assert_eq!(markdown, "Before.\n\n::: bibliography 1041\n\nAfter.\n\n::: bibliography\n");
        let rebuilt = import_markdown_to_docx_bytes(markdown.as_bytes()).unwrap();
        let document = crate::read_docx(&rebuilt).unwrap();
        let fields = document.flow.as_ref().unwrap().body.iter().filter_map(|block| {
            match block {
                Block::Paragraph(p) if p.field_end => p.field_start.as_deref(),
                _ => None,
            }
        }).collect::<Vec<_>>();
        assert_eq!(fields, [r"BIBLIOGRAPHY \l 1041", "BIBLIOGRAPHY"]);

        let mut package = ibis_ooxml::Package::open(docx).unwrap();
        let part = "word/document.xml";
        let mut xml = String::from_utf8(package.read(part).unwrap()).unwrap();
        let field = xml.find("BIBLIOGRAPHY").unwrap();
        let end = field + xml[field..].find("</w:p>").unwrap();
        xml.insert_str(end, "<w:r><w:t>Inline suffix.</w:t></w:r>");
        package.set_bytes(part, xml.into_bytes());
        let mixed = package.save(ibis_ooxml::SaveOptions::default()).unwrap();
        let exported = export_docx_to_markdown(&mixed).unwrap();
        assert!(!exported.contains("::: bibliography 1041"));
        assert!(exported.contains("Inline suffix."));
        assert!(exported.contains("::: bibliography"));
    }

    #[test]
    fn word_bibliography_sources_round_trip_through_document_metadata() {
        let xml = r#"<b:Sources xmlns:b="http://schemas.openxmlformats.org/officeDocument/2006/bibliography">
<b:Source><b:Tag>Tanaka_2025</b:Tag><b:SourceType>Book</b:SourceType>
<b:Author><b:Author><b:NameList><b:Person><b:Last>田中</b:Last></b:Person></b:NameList></b:Author></b:Author>
<b:Title>研究と実践 &amp; 検証</b:Title><b:Year>2025</b:Year></b:Source>
</b:Sources>"#;
        let markdown = format!("```word-bibliography\n{xml}\n```\n\n参照 {{{{cite:Tanaka_2025:1041}}}}。\n");
        let bytes = import_markdown_to_docx_bytes(markdown.as_bytes()).unwrap();
        let package = ibis_ooxml::Package::open(bytes.clone()).unwrap();
        let main = "word/document.xml";
        let source_part = package.relationships(main).unwrap().into_iter()
            .filter(|rel| crate::bibliography::is_custom_xml(&rel.kind))
            .filter_map(|rel| rel.target_part(main))
            .find(|part| package.read(part).unwrap() == xml.as_bytes())
            .expect("Word bibliography part linked to document");
        let props = package.relationships(&source_part).unwrap().into_iter()
            .find(|rel| rel.kind.ends_with("/customXmlProps")).unwrap()
            .target_part(&source_part).unwrap();
        assert!(String::from_utf8(package.read(&props).unwrap()).unwrap().contains("ds:schemaRef"));

        let model = crate::read_docx(&bytes).unwrap();
        let flow = model.flow.as_ref().unwrap();
        assert_eq!(flow.bibliography_sources, [xml]);
        assert_eq!(flow.body.len(), 1);
        let exported = export_docx_to_markdown(&bytes).unwrap();
        assert_eq!(exported, markdown);
        let rebuilt = import_markdown_to_docx_bytes(exported.as_bytes()).unwrap();
        assert_eq!(export_docx_to_markdown(&rebuilt).unwrap(), markdown);
        assert!(bibliography_fence("```word-bibliography\n<Sources/>\n```").is_none());
    }

    #[test]
    fn citation_tags_locales_and_pages_round_trip_as_word_fields() {
        let input = "See {{cite:Smith-2024}}, {{cite:Smith-2024#12}}, and {{cite:Tanaka_2025:1041#12–15}}.";
        let docx = import_markdown_to_docx_bytes(input.as_bytes()).unwrap();
        let presentation = crate::read(&docx).unwrap();
        let Block::Paragraph(paragraph) = &presentation.flow.as_ref().unwrap().body[0] else {
            panic!("expected a paragraph");
        };
        let fields = paragraph.runs.iter().filter_map(|run| match &run.kind {
            FlowRunKind::Field { instruction, .. } => Some(instruction.as_str()),
            _ => None,
        }).collect::<Vec<_>>();
        assert_eq!(fields, [
            "CITATION Smith-2024",
            r#"CITATION Smith-2024 \p "12""#,
            r#"CITATION Tanaka_2025 \l 1041 \p "12–15""#,
        ]);
        assert_eq!(export_docx_to_markdown(&docx).unwrap().trim(), input);
        assert_eq!(format_markdown_inline_field(r#"CITATION "Tanaka_2025" \l 1041"#, "(田中, 2025)"),
                   "{{cite:Tanaka_2025:1041}}");
        assert_eq!(format_markdown_inline_field(r"CITATION Tanaka_2025 \p 12-15 \l 1041", ""),
                   "{{cite:Tanaka_2025:1041#12-15}}");
        assert_eq!(format_markdown_inline_field(r"CITATION Tanaka_2025 \p 12 \m Smith-2024 \f see", "(田中, 2025)"),
                   "(田中, 2025)");
        assert!(markdown_inline_field("{{cite:Tanaka_2025#12-}}").is_none());
        assert!(markdown_inline_field("{{cite:Tanaka_2025:invalid}}").is_none());
    }

    #[test]
    fn multisource_citations_keep_order_and_per_source_switches() {
        let input = "See {{cite:Tanaka_2025:1041#12–15;Smith-2024:1033#24;Suzuki_2023}}.";
        let docx = import_markdown_to_docx_bytes(input.as_bytes()).unwrap();
        let presentation = crate::read(&docx).unwrap();
        let Block::Paragraph(paragraph) = &presentation.flow.as_ref().unwrap().body[0] else {
            panic!("expected a paragraph");
        };
        assert!(paragraph.runs.iter().any(|run| matches!(&run.kind,
            FlowRunKind::Field { instruction, .. }
                if instruction == r#"CITATION Tanaka_2025 \l 1041 \p "12–15" \m Smith-2024 \l 1033 \p "24" \m Suzuki_2023"#
        )));
        assert_eq!(export_docx_to_markdown(&docx).unwrap().trim(), input);
        assert!(markdown_inline_field("{{cite:Tanaka_2025;}}").is_none());
        assert!(format_markdown_citation("Tanaka_2025", &[r"\m", "Smith-2024", r"\p"]).is_none());
    }

    #[test]
    fn caption_numbers_and_forward_references_round_trip_and_renumber() {
        fn fields(data: &[u8]) -> Vec<(String, String)> {
            let presentation = crate::read(data).unwrap();
            presentation.flow.as_ref().unwrap().body.iter()
                .filter_map(|block| match block {
                    Block::Paragraph(paragraph) => Some(&paragraph.runs),
                    _ => None,
                })
                .flatten()
                .filter_map(|run| match &run.kind {
                    FlowRunKind::Field { instruction, shown } => Some((instruction.clone(), shown.clone())),
                    _ => None,
                })
                .collect()
        }

        let input = b"See equation ({{ref:eq_energy_number}}).

$$E=mc^2$$ {#eq_energy}

{{seq:equation}} {#eq_energy_number}

Figure {{seq:figure}} {#fig_setup}

Table {{seq:table}} {#tbl_results}
";
        let original = import_markdown_to_docx_bytes(input).unwrap();
        let expected = [
            (r"REF eq_energy_number \h".into(), "1".into()),
            ("SEQ Equation".into(), "1".into()),
            ("SEQ Figure".into(), "1".into()),
            ("SEQ Table".into(), "1".into()),
        ];
        assert_eq!(fields(&original), expected);
        let markdown = export_docx_to_markdown(&original).unwrap();
        assert!(markdown.contains("{{seq:equation}} {#eq_energy_number}"));
        assert!(markdown.contains("{{ref:eq_energy_number}}"));
        let rebuilt = import_markdown_to_docx_bytes(markdown.as_bytes()).unwrap();
        assert_eq!(fields(&rebuilt), expected);

        let earlier = format!("{{{{seq:equation}}}} {{#eq_earlier_number}}\n\n{markdown}");
        let renumbered = import_markdown_to_docx_bytes(earlier.as_bytes()).unwrap();
        assert_eq!(
            fields(&renumbered),
            [
                ("SEQ Equation".into(), "1".into()),
                (r"REF eq_energy_number \h".into(), "2".into()),
                ("SEQ Equation".into(), "2".into()),
                ("SEQ Figure".into(), "1".into()),
                ("SEQ Table".into(), "1".into()),
            ],
        );
    }

    #[test]
    fn okf_properties_update_only_selected_values_after_docx_edits() {
        let input = b"---\ntype: Metric\n# Owner annotation\ntitle: \"Old # name\"  # keep title comment\ndescription: Before\ntags: [one, two] # keep tags comment\nx-nested:\n  title: leave unchanged\n---\n\nOriginal body.\n";
        let data = import_markdown_to_docx_bytes(input).unwrap();
        let mut opened = crate::open(data).unwrap();
        let flow = Arc::make_mut(opened.presentation.flow.as_mut().unwrap());
        assert_eq!(flow.properties.title.as_deref(), Some("Old # name"));
        assert_eq!(flow.properties.keywords.as_deref(), Some("one, two"));
        flow.properties.title = Some("New # name".into());
        flow.properties.description = Some("After".into());
        flow.properties.keywords = Some("three, four".into());
        let Block::Paragraph(paragraph) = &mut flow.body[0] else { panic!("expected paragraph") };
        paragraph.runs[0].kind = FlowRunKind::Text("Updated body.".into());
        let saved = opened.source.save(&opened.presentation, SaveOptions::default()).unwrap();
        let output = export_docx_to_markdown(&saved).unwrap();
        let expected = std::str::from_utf8(input).unwrap()
            .replace("Old # name", "New # name")
            .replace("description: Before", "description: \"After\"")
            .replace("[one, two]", "[\"three\",\"four\"]")
            .replace("Original body.", "Updated body.");
        assert_eq!(output.trim_end(), expected.trim_end());
    }

    #[test]
    fn okf_unsafe_property_edits_leave_yaml_and_report_the_key() {
        let input = b"---\ntype: Metric\ndescription: |\n  Two lines of description.\n  Original formatting.\ntags: [\"one,two\"]\n---\n\nBody.\n";
        let mut opened = open_markdown(input.to_vec()).unwrap();
        let flow = Arc::make_mut(opened.presentation.flow.as_mut().unwrap());
        flow.properties.description = Some("New".into());
        flow.properties.keywords = Some("three".into());
        let result = export_document_markdown_with_diagnostics(&opened.presentation, DocumentMarkdownOptions::default()).unwrap();
        assert_eq!(result.markdown.trim_end(), std::str::from_utf8(input).unwrap().trim_end());
        let keys: Vec<_> = result.diagnostics.iter().map(|diagnostic| {
            assert_eq!(diagnostic.extension, "okf");
            assert_eq!(diagnostic.issue, SourceIssue::Incompatible);
            diagnostic.location.as_str()
        }).collect();
        assert_eq!(keys, ["description", "tags"]);
    }

    #[test]
    fn typed_markdown_preserves_unknown_yaml_through_docx() {
        let metadata = "type: presentation\nx-ibis-format: document\ntitle: Metric\nx-sample:\n  detail: [one, two]\n";
        let source = format!("---\n{metadata}---\n\nOriginal text.\n");
        assert!(!is_presentation_markdown(source.as_bytes()));
        let docx = import_markdown_to_docx_bytes(source.as_bytes()).unwrap();
        let mut opened = crate::open(docx).unwrap();
        let flow = Arc::make_mut(opened.presentation.flow.as_mut().unwrap());
        let Block::Paragraph(paragraph) = &mut flow.body[0] else { panic!("expected paragraph") };
        paragraph.runs[0].kind = FlowRunKind::Text("Edited text.".into());
        let updated = opened.source.save(&opened.presentation, SaveOptions::default()).unwrap();
        let exported = export_docx_to_markdown(&updated).unwrap();
        assert!(exported.starts_with(&format!("---\n{metadata}---\n")), "{exported}");
        assert!(exported.contains("Edited text."), "{exported}");
    }

    #[test]
    fn markdown_callouts_and_unknown_frontmatter_round_trip() {
        for (source, expected, title) in [
            ("> [!IMPORTANT] 実装必須機能\n> 最初の段落。\n>\n> - 箇条一\n> - 箇条二\n>\n> 最後の段落。\n", None, Some(("実装必須機能", "IMPORTANT"))),
            ("---\nx-ibis-blocks: { must: { title: 実装必須機能, tone: important } }\n---\n\n> [!must]\n> 本文。\n", None, Some(("実装必須機能", "IMPORTANT"))),
            ("---\nx-ibis-blocks:\n  City-Rule_2: { title: '条文: 詳細', tone: warning }\n---\n\n> [!City-Rule_2]+\n>\n> 本文。\n", None, Some(("条文: 詳細", "WARNING"))),
            ("> [!memo]\n> 本文。\n", None, Some(("memo", "NOTE"))),
            ("> [!tip]- 折りたたみ\n> 本文。\n", None, Some(("折りたたみ", "TIP"))),
            ("> 段落。\n>\n> - 箇条一\n> - 箇条二\n", None, None),
            ("---\nlang: ja\nclass: spec\nvfm:\n  hardLineBreaks: true\n  nested:\n    - name: 日本語\n---\n\n本文。\n", None, None),
            ("> [!NOTE] 題名\n> ## 見出し\n>\n> ```sh\n> echo ready\n> ```\n", None, Some(("題名", "NOTE"))),
            (":::{important}\n段落。\n\n- 箇条一\n- 箇条二\n:::\n", Some("> [!IMPORTANT]\n> 段落。\n>\n> - 箇条一\n> - 箇条二\n"), Some(("IMPORTANT", "IMPORTANT"))),
        ] {
            let expected = expected.unwrap_or(source);
            let opened = open_markdown(source.as_bytes().to_vec()).unwrap();
            let markdown = export_presentation_to_markdown(&opened.presentation).unwrap();
            assert_eq!(markdown, expected, "{source}");
            let reopened = open_markdown(markdown.into_bytes()).unwrap();
            assert_eq!(export_presentation_to_markdown(&reopened.presentation).unwrap(), expected);

            let docx = import_markdown_to_docx_bytes(source.as_bytes()).unwrap();
            let reopened_docx = crate::read_docx(&docx).unwrap();
            assert_eq!(export_presentation_to_markdown(&reopened_docx).unwrap(), expected, "{source}");
            if let Some((title, tone)) = title {
                for presentation in [&opened.presentation, &reopened_docx] {
                    let flow = presentation.flow.as_ref().unwrap();
                    let Block::Paragraph(heading) = &flow.body[0] else { panic!("expected a callout title") };
                    assert_eq!(heading.text(), title);
                    let (accent, background) = callout_colors(tone);
                    assert_eq!(heading.direct.borders[3].flatten().unwrap().color, accent);
                    assert_eq!(heading.direct.shading, Some(Some(background)));
                }
            }
        }
    }

    #[test]
    fn markdown_exports_legacy_docx_alerts() {
        let opened = open_markdown(b"NOTE  \nOld callout.\n".to_vec()).unwrap();
        let mut presentation = opened.presentation;
        let flow = Arc::make_mut(presentation.flow.as_mut().unwrap());
        let Block::Paragraph(paragraph) = &mut flow.body[0] else { panic!("expected legacy paragraph") };
        paragraph.runs[0].format.bold = Some(true);
        paragraph.direct.borders[3] = Some(Some(markdown_quote_border(Rgb(0x0969DA))));
        let docx = opened.source.save(&presentation, SaveOptions::default()).unwrap();
        assert_eq!(export_docx_to_markdown(&docx).unwrap(), "> [!NOTE]\n> Old callout.\n");
    }

    #[test]
    fn markdown_rubies_save_a_smaller_annotation_above_the_base() {
        let bytes = super::import_markdown_to_docx_bytes("# {山路|やまみち}\n\n｜漢字《かんじ》\n".as_bytes()).unwrap();
        let opened = crate::open(bytes).unwrap();
        let flow = opened.presentation.flow.unwrap();
        let paragraphs = ibis_doc_model::flow_command::all_paragraphs(&flow);
        let mut found = 0;
        for paragraph in paragraphs {
            for run in &paragraph.runs {
                if let FlowRunKind::Ruby { size, raise, .. } = &run.kind {
                    let (expected_size, expected_raise, _) = ibis_doc_model::new_ruby_defaults(run.style.size);
                    assert!(*size > 0 && *size < run.style.size);
                    assert_eq!(*size, expected_size);
                    assert_eq!(*raise, expected_raise);
                    found += 1;
                }
            }
        }
        assert_eq!(found, 2);
    }

    #[test]
    fn myst_reuses_word_bookmarks_links_and_alerts() {
        let source = b"See [Results](#results).

Introduction.
(results)=
## Results

```{note}
A **check**.
```

Ordinary paragraph.
:::{warning}
First line
second line.
:::

::: bibliography
";
        let docx = import_markdown_to_docx_bytes(source).unwrap();
        let markdown = export_docx_to_markdown(&docx).unwrap();
        assert!(markdown.contains("[Results](#results)"), "{markdown}");
        assert!(markdown.contains("## Results"), "{markdown}");
        let model = crate::read_docx(&docx).unwrap();
        let flow = model.flow.unwrap();
        assert!(flow.body.iter().any(|b| matches!(b, Block::Paragraph(p) if p.bookmarks.iter().any(|bm| bm == "results"))));
        assert!(markdown.contains("> [!NOTE]\n> A **check**."), "{markdown}");
        assert!(markdown.contains("> [!WARNING]\n> First line second line."), "{markdown}");
        assert!(markdown.contains("::: bibliography"), "{markdown}");
    }

    #[test]
    fn word_directives_and_obsidian_syntax_can_share_a_manuscript() {
        let source = b"::: toc

## Results {#Results}

See [[#Results|the results]] and `[[#Results]]`.

> [!hint]
> Check again.

[[toc]]

[[bibliography]]

[[bibliography:1041]]

::: bibliography unknown

::: bibliography 1041
";
        let docx = import_markdown_to_docx_bytes(source).unwrap();
        let markdown = export_docx_to_markdown(&docx).unwrap();
        assert!(markdown.contains("[the results](#Results)"), "{markdown}");
        assert!(markdown.contains("`[[#Results]]`"), "{markdown}");
        assert!(markdown.contains("> [!hint]\n> Check again."), "{markdown}");
        assert!(markdown.contains("::: toc"), "{markdown}");
        assert!(markdown.contains("::: bibliography 1041"), "{markdown}");
        assert!(markdown.contains("\n[[toc]]\n"), "{markdown}");
        assert!(markdown.contains("\n[[bibliography]]\n"), "{markdown}");
        assert!(markdown.contains("\n[[bibliography:1041]]\n"), "{markdown}");
        assert!(markdown.contains("\n::: bibliography unknown\n"), "{markdown}");

        let rebuilt = import_markdown_to_docx_bytes(markdown.as_bytes()).unwrap();
        let document = crate::read(&rebuilt).unwrap().flow.unwrap();
        let fields: Vec<_> = document
            .body
            .iter()
            .filter_map(|block| match block {
                Block::Paragraph(p) => p.field_start.as_deref(),
                _ => None,
            })
            .collect();
        assert_eq!(fields, [r#"TOC \o "1-3" \h \z \u"#, r"BIBLIOGRAPHY \l 1041"]);
        assert_eq!(export_docx_to_markdown(&rebuilt).unwrap(), markdown);
    }

    #[test]
    fn equation_bookmarks_and_internal_links_survive_docx_round_trip() {
        let input = br"See the [energy equation](#eq_energy).

$$
E=mc^2
$$ {#eq_energy}

$$a=b$$ {#eq_inline_source}

Following paragraph.
";
        let docx = import_markdown_to_docx_bytes(input).unwrap();
        // Word can move a paragraph-wide bookmark start out of the paragraph.
        let mut package = ibis_ooxml::Package::open(docx).unwrap();
        let mut xml = String::from_utf8(package.read("word/document.xml").unwrap()).unwrap();
        let name = xml.find("w:name=\"eq_energy\"").unwrap();
        let start = xml[..name].rfind("<w:bookmarkStart ").unwrap();
        let end = name + xml[name..].find("/>").unwrap() + 2;
        let paragraph = xml[..start].rfind("<w:p ").or_else(|| xml[..start].rfind("<w:p>")).unwrap();
        let bookmark = xml[start..end].to_owned();
        xml.replace_range(start..end, "");
        xml.insert_str(paragraph, &bookmark);
        package.set_bytes("word/document.xml", xml.into_bytes());
        let docx = package.save(ibis_ooxml::SaveOptions::default()).unwrap();
        let markdown = export_docx_to_markdown(&docx).unwrap();
        assert!(markdown.contains("[energy equation](#eq_energy)"));
        assert!(markdown.contains("$$ {#eq_energy}"));
        assert!(markdown.contains("$$ {#eq_inline_source}"));
        assert!(markdown.contains("Following paragraph."));

        let mut opened = crate::open(docx).unwrap();
        let flow = std::sync::Arc::make_mut(opened.presentation.flow.as_mut().unwrap());
        let Block::Paragraph(equation) = &mut flow.body[1] else { panic!("expected an equation") };
        equation.bookmarks.clear();
        let unbookmarked = opened.source.save(&opened.presentation, SaveOptions::default()).unwrap();
        let package = ibis_ooxml::Package::open(unbookmarked).unwrap();
        let xml = String::from_utf8(package.read("word/document.xml").unwrap()).unwrap();
        assert!(!xml.contains("w:name=\"eq_energy\""));
        assert!(xml.contains("w:name=\"eq_inline_source\""));

        let rebuilt = import_markdown_to_docx_bytes(markdown.as_bytes()).unwrap();
        let presentation = crate::read(&rebuilt).unwrap();
        let flow = presentation.flow.unwrap();
        let [Block::Paragraph(reference), Block::Paragraph(equation), ..] = flow.body.as_slice() else {
            panic!("expected a reference followed by a display equation");
        };
        assert!(reference.runs.iter().any(|run| {
            matches!(&run.link, Some(Link::Anchor(anchor)) if anchor == "eq_energy")
        }));
        assert_eq!(equation.bookmarks, ["eq_energy"]);
        assert!(matches!(equation.runs[0].kind, FlowRunKind::Math { display: true, .. }));
    }

    #[test]
    fn docx_markdown_round_trip_keeps_matrix_and_equation_array_structure() {
        // Inject independent OMML instead of using our Markdown or OMML writer
        // to construct the input equations.
        let equations = r#"
<w:p><m:oMathPara><m:oMath><m:m>
  <m:mr><m:e><m:r><m:t>a</m:t></m:r></m:e><m:e><m:r><m:t>b</m:t></m:r></m:e></m:mr>
  <m:mr><m:e><m:r><m:t>c</m:t></m:r></m:e><m:e><m:r><m:t>d</m:t></m:r></m:e></m:mr>
</m:m></m:oMath></m:oMathPara></w:p>
<w:p><m:oMathPara><m:oMath><m:eqArr>
  <m:e><m:r><m:t>x</m:t></m:r><m:r><m:rPr><m:aln/></m:rPr><m:t>=1</m:t></m:r></m:e>
  <m:e><m:r><m:rPr><m:aln m:val="0"/></m:rPr><m:t>yy</m:t></m:r><m:box>
    <m:boxPr><m:opEmu/><m:aln/></m:boxPr><m:e><m:r><m:t>=</m:t></m:r></m:e>
  </m:box><m:r><m:t>2</m:t></m:r></m:e>
</m:eqArr></m:oMath></m:oMathPara></w:p>"#;
        let template = import_markdown_to_docx_bytes(b"Math\n").unwrap();
        let mut package = ibis_ooxml::Package::open(template).unwrap();
        let xml = String::from_utf8(package.read("word/document.xml").unwrap()).unwrap();
        let xml = xml.replace(
            "<w:body>",
            &format!(
                "<w:body xmlns:m=\"http://schemas.openxmlformats.org/officeDocument/2006/math\">{equations}"
            ),
        );
        package.set_bytes("word/document.xml", xml.into_bytes());
        let original = package.save(ibis_ooxml::SaveOptions::default()).unwrap();

        let markdown = export_docx_to_markdown(&original).unwrap();
        assert!(markdown.contains(r"\begin{matrix}a & b \\ c & d\end{matrix}"));
        assert!(markdown.contains(r"\begin{aligned}x&=1 \\ yy&=2\end{aligned}"));

        let rebuilt = import_markdown_to_docx_bytes(markdown.as_bytes()).unwrap();
        let presentation = crate::read(&rebuilt).unwrap();
        let flow = presentation.flow.unwrap();
        let formulas: Vec<_> = flow.body.iter().filter_map(|block| {
            let Block::Paragraph(paragraph) = block else { return None };
            let [run] = paragraph.runs.as_slice() else { return None };
            let FlowRunKind::Math { math, display: true, .. } = &run.kind else { return None };
            Some(math)
        }).collect();
        use ibis_doc_model::math::Math;
        let [Math::Matrix(matrix), Math::EqArray(rows)] = formulas.as_slice() else {
            panic!("expected an editable matrix and equation array: {formulas:?}");
        };
        let cells: Vec<Vec<_>> = matrix.iter().map(|row| row.iter().map(Math::linear).collect()).collect();
        assert_eq!(cells, [vec!["a", "b"], vec!["c", "d"]]);
        assert_eq!(rows.iter().map(Math::linear).collect::<Vec<_>>(), ["x&=1", "yy&=2"]);
    }

    #[test]
    fn docx_markdown_round_trip_keeps_explicit_operator_limits() {
        fn limit_placement(data: &[u8]) -> Vec<(bool, bool, String, String)> {
            let presentation = crate::read(data).unwrap();
            let mut placements = Vec::new();
            for block in &presentation.flow.as_ref().unwrap().body {
                let Block::Paragraph(paragraph) = block else { continue };
                for run in &paragraph.runs {
                    if let FlowRunKind::Math { math, display, .. } = &run.kind {
                        let operator = match math {
                            ibis_doc_model::math::Math::Row(items) => &items[0],
                            operator => operator,
                        };
                        let ibis_doc_model::math::Math::Nary {
                            stacked, sub: Some(sub), sup: Some(sup), ..
                        } = operator else {
                            panic!("expected editable operator with two limits: {operator:?}");
                        };
                        placements.push((*display, *stacked, sub.to_latex(), sup.to_latex()));
                    }
                }
            }
            placements
        }

        let markdown = br"Inline $\int\limits_{0}^{1} x$.

$$
\sum\nolimits_{i=0}^{n} x_i
$$
";
        let docx = import_markdown_to_docx_bytes(markdown).unwrap();
        let expected = vec![
            (false, true, "0".into(), "1".into()),
            (true, false, "i=0".into(), "n".into()),
        ];
        assert_eq!(limit_placement(&docx), expected);
        let exported = export_docx_to_markdown(&docx).unwrap();
        assert!(exported.contains(r"\int\limits_{0}^{1}"));
        assert!(exported.contains(r"\sum\nolimits_{i=0}^{n}"));
        let saved_again = import_markdown_to_docx_bytes(exported.as_bytes()).unwrap();
        assert_eq!(limit_placement(&saved_again), expected);
    }

    #[test]
    fn detects_markdown_vs_csv() {
        assert!(is_markdown(b"# Heading 1\n\nSome paragraph."));
        assert!(is_markdown(b"---\ntitle: Test\n---\nHello"));
        assert!(is_markdown(b"| A | B |\n| --- | --- |\n| 1 | 2 |\n"));
        assert!(!is_markdown(b"name,age,city\nAlice,30,Tokyo\nBob,25,Osaka\n"));
        assert!(!is_markdown(b"PK\x03\x04\x14\x00"));
    }

    #[test]
    fn rich_markdown_roundtrips_and_saves_to_valid_docx() {
        let md = r#"---
title: "2026年度 技術戦略レポート"
subtitle: "Cloudflare Artifacts × ibisOffice"
author: "masanork"
keywords: "markdown, ooxml, gitops"
size: A4
columns: 2
column_separator: true
style_set: modern
paragraph_spacing: relaxed
header: "機密文書 - {filename}"
footer: "{page}"
watermark: "社外秘"
track_changes: true
---

# 第1章 はじめに {#intro align=center}

本書は **太字**、*斜体*、***太字斜体***、~~取消線~~、++下線++、==蛍光ペン==、上付き x^2^、下付き H~2~O、および `inline_code()` を備えたリッチ Markdown 文書です[^1]。
また日本語組版として {漢字|かんじ} や ｜青空文庫《あおぞらぶんこ》、傍点《《強調表現》》、縦中横 [26]{.tcy}、リンク [sorane](https://docs.sorane.dev) にも対応しています。

変更履歴として {++追加されたテキスト++} と {--削除されたテキスト--}、およびレビューコメント対象語句{>>masanork: ここを要確認<<}を含みます。

> [!IMPORTANT]
> Git リポジトリ上の Markdown を直接 ibisOffice のページレイアウトで編集・保存できます。

- 箇条書きアイテム 1
  - ネストされたアイテム 1.1
- [ ] 未完了タスク
- [x] 完了済みタスク

1. 番号付きリスト 1
2. 番号付きリスト 2

$$
\frac{-b \pm \sqrt{b^2 - 4ac}}{2a}
$$

```rust
fn main() {
    println!("Hello, ibisOffice Markdown!");
}
```

| 項目 | 2025年度 | 2026年度 |
| :--- | :---: | ---: |
| 売上高 | 120 | 180 |
| 営業利益 | 30 | 55 |

```chart
type: column
title: 年度別業績推移
categories: [Q1, Q2, Q3, Q4]
series:
  - name: 2025年度, values: [25, 30, 28, 37]
  - name: 2026年度, values: [40, 45, 42, 53]
```

\newpage

## 第2章 まとめ

インライン数式 $E = mc^2$ のテストです。

[^1]: 脚注の本文です。**書式**も使えます。
"#;

        // 1. Open as rich Markdown
        let opened = open_markdown(md.as_bytes().to_vec()).expect("open_markdown succeeds");
        let flow = opened.presentation.flow.as_ref().expect("flow document present");

        assert_eq!(flow.properties.title.as_deref(), Some("2026年度 技術戦略レポート"));
        assert_eq!(flow.properties.creator.as_deref(), Some("masanork"));
        assert_eq!(flow.page.columns.count, 2);
        assert!(flow.page.columns.separator);
        assert_eq!(flow.watermark.as_ref().map(|w| w.text.as_str()), Some("社外秘"));
        assert!(flow.track_changes);
        assert_eq!(flow.footnotes.len(), 1);
        assert_eq!(flow.comments.len(), 1);

        // 2. Save to .docx and re-read via read_docx to verify 100% OOXML compatibility!
        let docx_bytes = opened
            .source
            .save(&opened.presentation, SaveOptions::default())
            .expect("saving Markdown-opened document to .docx succeeds");
        let reread = crate::read_docx(&docx_bytes).expect("re-reading saved .docx succeeds");
        let reread_flow = reread.flow.as_ref().expect("reread flow");

        assert_eq!(reread_flow.properties.title.as_deref(), Some("2026年度 技術戦略レポート"));
        assert_eq!(reread_flow.page.columns.count, 2);
        assert_eq!(reread_flow.footnotes.len(), 1);
        assert_eq!(reread_flow.comments.len(), 1);
        assert_eq!(
            reread_flow.watermark.as_ref().map(|w| w.text.as_str()),
            Some("社外秘")
        );

        // Verify chart survived .docx save & reread with custom title and 2 series!
        let mut found_chart = None;
        for b in &reread_flow.body {
            if let Block::Paragraph(p) = b {
                for r in &p.runs {
                    if let FlowRunKind::Shape(s) = &r.kind
                        && let ShapeKind::Chart(c) = &s.kind
                    {
                        found_chart = Some((**c).clone());
                    }
                }
            }
        }
        let chart = found_chart.expect("chart saved and reread from .docx");
        assert_eq!(chart.title.as_ref().map(|t| t.text.as_str()), Some("年度別業績推移"));
        let series: Vec<&Series> = chart.groups.iter().flat_map(|g| &g.series).collect();
        assert_eq!(series.len(), 2);
        assert_eq!(series[0].name, "2025年度");
        assert_eq!(series[1].name, "2026年度");
        assert_eq!(series[0].categories, vec!["Q1", "Q2", "Q3", "Q4"]);

        // 3. Export back to Markdown and verify key constructs roundtrip
        let exported_md = export_markdown(flow, &opened.presentation.media);
        assert!(
            exported_md.contains("title: \"2026年度 技術戦略レポート\"")
                || exported_md.contains("title: 2026年度 技術戦略レポート"),
            "exported_md={exported_md}"
        );
        assert!(exported_md.contains("columns: 2"));
        assert!(exported_md.contains("# 第1章 はじめに {#intro align=center}"));
        assert!(exported_md.contains("{漢字|かんじ}"));
        assert!(exported_md.contains("《《強調表現》》"));
        assert!(exported_md.contains("[26]{.tcy}"));
        assert!(exported_md.contains("{++追加されたテキスト++}"));
        assert!(exported_md.contains("{--削除されたテキスト--}"));
        assert!(exported_md.contains("{>>masanork: ここを要確認<<}"));
        assert!(exported_md.contains("> [!IMPORTANT]"));
        assert!(exported_md.contains("- [ ] 未完了タスク"));
        assert!(exported_md.contains("- [x] 完了済みタスク"));
        assert!(exported_md.contains("```chart"));
        assert!(exported_md.contains("[^1]: 脚注の本文です。**書式**も使えます。"));
    }

    #[test]
    fn detects_markdown_edge_cases() {
        assert!(is_markdown(b"1. First item\n2. Second item\n"));
        assert!(is_markdown(b"Hello\n\n---\n\nWorld\n"));
        assert!(is_markdown(b"Use `cargo test` to verify.\n"));
        assert!(is_markdown(b"This is ~~deprecated~~ and ==important==.\n"));
        assert!(!is_markdown(b""));
        assert!(!is_markdown(b"   \n\t\n"));
        assert!(!is_markdown(b"col1,col2,col3\n1,2,3\n4,5,6\n"));
        assert!(!is_markdown(b"plain text without any markdown markers\njust two lines\n"));
        assert!(!is_markdown(b"hello\x00world"));
    }

    #[test]
    fn loads_local_relative_images_and_rejects_traversal() {
        let dir = std::env::temp_dir().join(format!("ibis_md_img_test_{}", std::process::id()));
        let img_dir = dir.join("images");
        std::fs::create_dir_all(&img_dir).unwrap();

        // Minimal PNG header + IHDR (400x200) so detect_image_format & infer_image_dimensions_px succeed.
        let mut png = Vec::new();
        png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&400u32.to_be_bytes());
        png.extend_from_slice(&200u32.to_be_bytes());
        png.extend_from_slice(&[8, 6, 0, 0, 0]);
        png.extend_from_slice(&[0; 4]);
        let img_path = img_dir.join("chart.png");
        std::fs::write(&img_path, &png).unwrap();

        let outside = dir.parent().unwrap().join("ibis_md_outside_test.png");
        std::fs::write(&outside, &png).unwrap();

        let md = format!(
            "# Image Test\n\n![sample](images/chart.png)\n\n![escape](../ibis_md_outside_test.png)\n\n![abs]({})\n\n![[images/chart.png|120]]\n\n![[images/chart.png|80x60]]\n\n![[../ibis_md_outside_test.png]]\n\n![[images/missing.png]]\n",
            outside.display()
        );
        let opened = open_markdown_with_base_dir(md.into_bytes(), Some(&dir)).expect("open_markdown_with_base_dir");
        let flow = opened.presentation.flow.as_ref().unwrap();

        let mut pictures = Vec::new();
        for b in &flow.body {
            if let Block::Paragraph(p) = b {
                for r in &p.runs {
                    if let FlowRunKind::Picture { media, size, look } = &r.kind {
                        pictures.push((*media, *size, look.alt_text.description.clone()));
                    }
                }
            }
        }
        assert_eq!(pictures.len(), 3, "only images inside base_dir should be loaded");
        assert_eq!(pictures[0].2, "sample");
        // 400x200 => 2:1 aspect ratio at 96 DPI (9525 EMU/px)
        assert_eq!(pictures[0].1.width, 400 * 9_525);
        assert_eq!(pictures[0].1.height, 200 * 9_525);

        assert_eq!(pictures[1].1, EmuSize::new(120 * 9_525, 60 * 9_525));
        assert_eq!(pictures[2].1, EmuSize::new(80 * 9_525, 60 * 9_525));
        let exported = export_markdown(flow, &opened.presentation.media);
        assert_eq!(exported.matches("data:image/png;base64,").count(), 3);
        assert!(exported.contains("![[images/missing.png]]"));
        assert!(exported.contains("![[../ibis_md_outside_test.png]]"));

        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_file(&outside);
    }

    #[test]
    fn fragment_blocks_roundtrip_for_clipboard() {
        let opened = crate::save::open(crate::blank::blank_file(crate::Kind::Document).unwrap()).unwrap();
        let mut doc = (**opened.presentation.flow.as_ref().unwrap()).clone();
        let mut media = opened.presentation.media.clone();

        let fragment = "## Subheading\n\nText with **bold**, ~~strike~~, and `code`.\n\n- item A\n- item B\n\n| K | V |\n| :--- | ---: |\n| x | 42 |\n\n```mermaid\npie\n  \"A\" : 70\n  \"B\" : 30\n```\n";
        let blocks = parse_markdown_fragment_blocks(fragment, &mut doc, &mut media).expect("parse fragment");
        assert!(blocks.len() >= 5);
        assert!(media.iter().any(|m| m.format == MediaFormat::Svg), "pie fragment should fall back to SVG");

        let exported = export_blocks_to_markdown(&blocks, &doc, &media);
        assert!(exported.contains("## Subheading"));
        assert!(exported.contains("**bold**"));
        assert!(exported.contains("~~strike~~"));
        assert!(exported.contains("`code`"));
        assert!(exported.contains("- item A"));
        assert!(exported.contains("| x | 42 |"));
        assert!(exported.contains("```mermaid\npie"));
    }

    #[test]
    fn parses_and_exports_alerts_nested_lists_and_tables() {
        let md = "\
> [!NOTE]
> Note body

> [!WARNING]
> Warning body

- level 0
  - level 1
    - level 2

| Left | Center | Right |
| :--- | :---: | ---: |
| a | b | c |
";
        let pres = read_markdown(md.as_bytes()).expect("read_markdown");
        let flow = pres.flow.as_ref().unwrap();
        let out = export_markdown(flow, &pres.media);
        assert!(out.contains("> [!NOTE]"));
        assert!(out.contains("> [!WARNING]"));
        assert!(out.contains("- level 0"));
        assert!(out.contains("  - level 1"));
        assert!(out.contains("    - level 2"));
        assert!(out.contains("| Left | Center | Right |"));
        assert!(out.contains("| :--- | :---: | ---: |"));
        assert!(out.contains("| a | b | c |"));
    }

    #[test]
    fn browser_html_renders_responsive_screens_and_roundtrips_through_office() {
        let html = r#"<style>
body { margin: 0; }
main { display: grid; grid-template-columns: 1fr 1fr; }
.first { height: 40px; background: #336699; }
.second { height: 40px; background: #cc5500; }
@media (max-width: 400px) { main { grid-template-columns: 1fr; } }
</style>
<main><section class="first"></section><section class="second"></section></main>
<pre>
```
通知設定 &amp; 保存
</pre>

"#;
        let screens = format!("````browser html width=480 height=120\n{html}````\n\n````window html width=320 height=120\n{html}````\n");
        let raster = |p: &Presentation| {
            p.media.iter().filter(|m| m.format == MediaFormat::Png)
                .map(|m| image::load_from_memory_with_format(&m.data, image::ImageFormat::Png).unwrap().to_rgb8())
                .collect::<Vec<_>>()
        };
        let verify = |p: &Presentation| {
            let images = raster(p);
            assert_eq!(images.len(), 2);
            let wide = images.iter().find(|i| i.width() == 480).unwrap();
            let narrow = images.iter().find(|i| i.width() == 320).unwrap();
            assert_eq!(wide.height(), 120);
            assert_eq!(narrow.height(), 120);
            assert_eq!(wide.get_pixel(300, 20).0, [0xcc, 0x55, 0x00]);
            assert_eq!(narrow.get_pixel(300, 20).0, [0x33, 0x66, 0x99]);
            assert_eq!(narrow.get_pixel(300, 60).0, [0xcc, 0x55, 0x00]);
            let markdown = export_presentation_to_markdown(p).unwrap();
            for info in ["browser html width=480 height=120", "window html width=320 height=120"] {
                assert!(markdown.contains(&format!("````{info}\n{html}````")), "{markdown}");
            }
        };

        let docx = import_markdown_to_docx_bytes(screens.as_bytes()).unwrap();
        verify(&crate::read(&docx).unwrap());
        let slide = format!("---\nmarp: true\n---\n# Settings\n\n{screens}");
        let pptx = import_markdown_to_pptx_bytes(slide.as_bytes()).unwrap();
        verify(&crate::read(&pptx).unwrap());

        // Security policy: `<script>` is rejected by sorane-mark and preserved as a diagnostic SVG.
        let with_script = "````browser html width=480 height=120\n<main>Hi</main><script>alert(1)</script>\n````\n";
        let script_pres = read_markdown(with_script.as_bytes()).unwrap();
        let svgs = script_pres
            .media
            .iter()
            .filter(|m| m.format == MediaFormat::Svg)
            .map(|m| std::str::from_utf8(&m.data).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(svgs.len(), 1);
        assert!(svgs[0].contains("Browser HTML preview unavailable"), "{}", svgs[0]);
        let rt = export_presentation_to_markdown(&script_pres).unwrap();
        assert!(rt.contains("<script>alert(1)</script>"), "{rt}");
    }

    #[test]
    fn browser_html_preserves_failed_previews_and_plain_browser_stays_a_text_mockup() {
        let bad = "~~~browser html width=15\n<button>Submit</button>\n~~~";
        let plain = "```browser\nurl: https://example.org\n<button>Submit</button>\n```";
        let markdown = format!("{bad}\n\n{plain}\n");
        let p = read_markdown(markdown.as_bytes()).unwrap();
        let svgs = p.media.iter().filter(|m| m.format == MediaFormat::Svg)
            .map(|m| std::str::from_utf8(&m.data).unwrap()).collect::<Vec<_>>();
        let pngs = p.media.iter().filter(|m| m.format == MediaFormat::Png).count();
        assert_eq!(svgs.len(), 1);
        assert!(svgs[0].contains("Browser HTML preview unavailable"));
        assert_eq!(pngs, 1, "expected plain browser mockup rendered as PNG via sorane-mark");
        let exported = export_presentation_to_markdown(&p).unwrap();
        assert!(exported.contains(&bad.replace("~~~", "```")), "{exported}");
        assert!(exported.contains("```browser\nurl: https://example.org\n<button>Submit</button>\n```"), "{exported}");
    }

    #[test]
    fn mermaid_fences_preserve_nested_delimiters_and_slide_markers() {
        let source = "zenuml\n```\n---\n# data\n<!-- notes: keep in source -->\n~~~\n";
        let markdown = format!("~~~~mermaid\n{source}~~~~\n");
        let expected = format!("````mermaid\n{source}````");
        let document = open_markdown(markdown.as_bytes().to_vec()).unwrap();
        let docx = document.source.save(&document.presentation, Default::default()).unwrap();
        let reopened = crate::read(&docx).unwrap();
        assert!(export_markdown(reopened.flow.as_ref().unwrap(), &reopened.media).contains(&expected));
        let slides = open_markdown_presentation(markdown.as_bytes().to_vec()).unwrap();
        assert_eq!(slides.presentation.slides.len(), 1);
        assert!(slides.presentation.slides[0].notes.is_empty());
        let pptx = slides.source.save(&slides.presentation, Default::default()).unwrap();
        let reopened = crate::read(&pptx).unwrap();
        assert!(export_presentation_markdown(&reopened).contains(&expected));
    }

    #[test]
    fn unsupported_and_empty_mermaid_fences_stay_code_blocks() {
        let md = "\
```mermaid
requirementDiagram
  requirement req1
```

```mermaid
```

```mermaid
C4Context
```
";
        let opened = open_markdown(md.as_bytes().to_vec()).expect("open_markdown");
        let flow = opened.presentation.flow.as_ref().expect("flow");
        let has_chart = flow.body.iter().any(|block| {
            matches!(
                block,
                Block::Paragraph(p)
                    if p.runs.iter().any(|r| matches!(&r.kind, FlowRunKind::Shape(s) if matches!(s.kind, ShapeKind::Chart(_))))
            )
        });
        assert!(!has_chart, "an unsupported fence must not become a chart");
        assert!(opened.presentation.media.iter().all(|m| m.format != MediaFormat::Svg));
        let exported = export_markdown(flow, &opened.presentation.media);
        assert!(exported.contains("requirementDiagram"), "exported:\n{exported}");
        assert!(exported.contains("C4Context"), "exported:\n{exported}");
        assert_eq!(exported.matches("```mermaid").count(), 3, "{exported}");
        let bytes = opened.source.save(&opened.presentation, Default::default()).unwrap();
        let document = crate::read(&bytes).unwrap();
        assert_eq!(export_markdown(document.flow.as_ref().unwrap(), &document.media), exported);

        let slides = open_markdown_presentation(md.as_bytes().to_vec()).unwrap();
        let bytes = slides.source.save(&slides.presentation, Default::default()).unwrap();
        let presentation = crate::read(&bytes).unwrap();
        let exported = export_presentation_markdown(&presentation);
        assert_eq!(exported.matches("```mermaid").count(), 3, "{exported}");
        assert!(exported.contains("requirementDiagram\n  requirement req1"), "{exported}");
    }

    #[test]
    fn pptx_mermaid_fences_keep_source_order_across_shape_kinds() {
        let markdown = r#"# 図の順序

導入

```mermaid
pie
  "承認" : 70
  "保留" : 30
```

```mermaid
flowchart LR
  A[受付] --> B[承認]
```

図の注記

```mermaid
zenuml
  Author.review()
```

```mermaid
xychart horizontal
  x-axis [一月, 二月]
  bar [10, 20]
```

まとめ
"#;
        let slides = open_markdown_presentation(markdown.as_bytes().to_vec()).unwrap();
        let pptx = slides.source.save(&slides.presentation, Default::default()).unwrap();
        let reopened = crate::read(&pptx).unwrap();
        let exported = export_presentation_markdown(&reopened);
        let (_, body) = split_frontmatter_body(exported.strip_prefix("---\n").unwrap()).unwrap();
        let actual: Vec<_> = body.lines().filter(|line| {
            !line.is_empty() && *line != PPTX_SLIDE_MARKER && !line.starts_with(PPTX_SHAPE_MARKER)
        }).collect();
        let expected: Vec<_> = markdown.lines().filter(|line| !line.is_empty()).collect();
        assert_eq!(actual, expected, "{exported}");
    }

    #[test]
    fn plantuml_sequence_uses_dads_width_and_preserves_the_source_on_export() {
        let source = r#"@startuml
participant "ポリシー担当" as A
participant "ルート認証局" as B
participant "下位認証局" as C
participant "検証サービス" as D
participant "利用者端末" as E
A -> B : 証明書ポリシーを改定し利用できるアルゴリズムを追加
B -> C : 新しい下位認証局証明書を発行
C -> E : 端末に新しい証明書を発行
D -> E : 検証に利用できる信頼アンカーの更新状況を確認
E -> E : 右端にある端末からローカル検証ログを送る
note right of E : 端末の更新手順は本文を参照
@enduml"#;
        let md = format!("---\ndesign_system: dads\ndoc_template: ds-guideline\n---\n\n```plantuml\n{source}\n```\n");
        let opened = open_markdown(md.into_bytes()).unwrap();
        let pres = &opened.presentation;
        let flow = pres.flow.as_ref().unwrap();
        let (size, media) = flow.body.iter().filter_map(|block| match block {
            Block::Paragraph(p) => p.runs.iter().find_map(|run| match &run.kind {
                FlowRunKind::Picture { look, size, media } if look.alt_text.title == "__plantuml__:plantuml" => {
                    assert_eq!(look.alt_text.description.trim_end(), source);
                    Some((size, media))
                }
                _ => None,
            }),
            _ => None,
        }).next().expect("readable PlantUML picture");
        let area = plantuml_body_area(&flow.page);
        assert!(size.width <= area.width && size.height <= area.height);
        let svg = &pres.media.iter().find(|part| part.id == *media).unwrap().data;
        let svg = std::str::from_utf8(svg).unwrap();
        let (width_px, height_px) = parse_svg_dimensions(svg);
        let scale = (size.width as f64 / (width_px as i64 * EMU_PER_PX) as f64)
            .min(size.height as f64 / (height_px as i64 * EMU_PER_PX) as f64);
        assert!(11.5 * 0.75 * scale >= 7.5, "{svg}");

        let docx = opened.source.save(pres, Default::default()).unwrap();
        assert!(export_docx_to_markdown(&docx).unwrap().contains(source));
    }

    #[test]
    fn plantuml_sequence_reports_an_unreadable_section_and_roundtrips_the_fence() {
        let source = "@startuml\nA -> B : 確認\n@enduml";
        let md = format!("```puml\n{source}\n```\n\n::: section {{\"break\":\"end\",\"columns\":12,\"column_gap\":0}}\n");
        let docx = import_markdown_to_docx_bytes(md.as_bytes()).unwrap();
        let opened = crate::read(&docx).unwrap();
        let flow = opened.flow.as_ref().unwrap();
        assert!(flow.body.iter().any(|block| matches!(block, Block::Paragraph(p)
            if p.runs.iter().any(|run| matches!(&run.kind, FlowRunKind::Text(text) if text.starts_with(PLANTUML_DIAGNOSTIC_PREFIX))))));
        let exported = export_docx_to_markdown(&docx).unwrap();
        assert!(exported.contains(&format!("```puml\n{source}\n```")), "{exported}");
        assert!(!exported.contains(PLANTUML_DIAGNOSTIC_PREFIX), "{exported}");
    }

    #[test]
    fn mermaid_diagrams_roundtrip_svg_and_native_charts() {
        let md = "\
# Mermaid

```mermaid
sequenceDiagram
  User->>API: Request
  API-->>User: Response
```

```mermaid
flowchart LR
  A[Start] --> B{Check}
  B -->|OK| C((Done))
```

```mermaid
pie showData
  title Share
  \"Chrome\" : 65
  \"Other\" : 35
```

```mermaid
xychart-beta
  title Sales
  x-axis [Jan, Feb]
  line [10, 20]
```
";
        let opened = open_markdown(md.as_bytes().to_vec()).expect("open_markdown");
        let pres = &opened.presentation;
        let flow = pres.flow.as_ref().unwrap();

        let svg_count = pres
            .media
            .iter()
            .filter(|m| m.format == MediaFormat::Svg)
            .count();
        assert_eq!(svg_count, 2, "sequenceDiagram and flowchart should produce 2 SVG media items");

        let has_native_chart = flow.body.iter().any(|b| {
            matches!(
                b,
                Block::Paragraph(p)
                    if p.runs.iter().any(|r| matches!(&r.kind, FlowRunKind::Shape(s) if matches!(s.kind, ShapeKind::Chart(_))))
            )
        });
        assert!(has_native_chart, "pie diagram should produce a native Office chart");
        let mut saw_pie_labels = false;
        for block in &flow.body {
            let Block::Paragraph(paragraph) = block else { continue };
            for run in &paragraph.runs {
                let FlowRunKind::Shape(shape) = &run.kind else { continue };
                let ShapeKind::Chart(chart) = &shape.kind else { continue };
                if chart.groups.iter().any(|group| matches!(group.kind, ChartType::Pie { .. })) {
                    saw_pie_labels = chart.groups.iter().flat_map(|group| &group.series).any(|series| {
                        series.labels.as_ref().is_some_and(|labels| labels.show_value && labels.show_percent)
                    });
                }
            }
        }
        assert!(saw_pie_labels, "pie showData should label the slices");

        // Verify .docx save + reread works cleanly
        let saved = opened.source.save(pres, Default::default()).expect("save docx");
        let reread = crate::read(&saved).expect("reread docx");
        assert!(reread.media.iter().any(|m| m.format == MediaFormat::Svg));

        // Verify Markdown export preserves mermaid source for SVG diagrams and chart YAML for native charts
        let exported = export_markdown(flow, &pres.media);
        assert!(exported.contains("```mermaid\nsequenceDiagram"));
        assert!(exported.contains("```mermaid\nflowchart LR"));
        assert!(exported.contains("```mermaid\npie showData"));
        assert!(exported.contains("```mermaid\nxychart-beta"));
        assert!(!exported.contains("```chart\ntype: pie"));
        assert!(!exported.contains("```chart\ntype: line"));

        let saved_md = opened.source.save(pres, Default::default()).expect("save docx for mermaid chart");
        let reread_md = crate::read(&saved_md).expect("reread mermaid chart");
        let reread_flow = reread_md.flow.as_ref().expect("flow");
        let reread_exported = export_markdown(reread_flow, &reread_md.media);
        assert!(reread_exported.contains("```mermaid\npie showData"), "saved docx should keep the pie fence:\n{reread_exported}");
        assert!(reread_exported.contains("```mermaid\nxychart-beta"), "saved docx should keep the line fence:\n{reread_exported}");

        let mut edited = opened.presentation.clone();
        let flow = std::sync::Arc::make_mut(edited.flow.as_mut().expect("flow"));
        let mut changed = false;
        for block in &mut flow.body {
            let Block::Paragraph(paragraph) = block else { continue };
            for run in &mut paragraph.runs {
                let FlowRunKind::Shape(shape) = &mut run.kind else { continue };
                let ShapeKind::Chart(chart) = &mut shape.kind else { continue };
                if let Some(value) = chart.groups.first_mut().and_then(|g| g.series.first_mut()).and_then(|s| s.values.first_mut()) {
                    *value = Some(Number(1.0));
                    changed = true;
                }
            }
        }
        assert!(changed, "pie chart value should be editable");
        // Header payloads have their own serialization and must not add body fallback diagnostics.
        let header_chart = flow.body.iter().find(|block| matches!(
            block,
            Block::Paragraph(paragraph) if paragraph.runs.iter().any(|run| matches!(
                &run.kind, FlowRunKind::Shape(shape) if matches!(shape.kind, ShapeKind::Chart(_))
            ))
        )).unwrap().clone();
        flow.header.push(header_chart);
        let export = export_document_markdown_with_diagnostics(&edited, Default::default()).unwrap();
        let diagnostics = export.diagnostics;
        assert_eq!(diagnostics.len(), 2);
        assert!(diagnostics.iter().all(|item| {
            item.extension == "mermaid" && item.issue == SourceIssue::Incompatible
        }));
        let edited_md = export.markdown;
        assert_eq!(edited_md, export_markdown(edited.flow.as_ref().unwrap(), &edited.media));
        assert!(edited_md.contains("```chart\ntype: pie"), "edited pie should leave Mermaid:\n{edited_md}");
        assert!(edited_md.contains("```chart\ntype: line"), "edited line should leave Mermaid:\n{edited_md}");
        assert!(!edited_md.contains("```mermaid\npie"));
        assert!(!edited_md.contains("```mermaid\nxychart-beta"));
    }

    #[test]
    fn japanese_mermaid_diagrams_survive_docx_and_pptx_save() {
        let diagrams = [
            "flowchart LR\n  A[申請受付] --> B{内容を確認する}\n  B --> C[承認]\n",
            "sequenceDiagram\n  利用者->>窓口: 長い申請内容を送信\n  窓口-->>利用者: 受付完了\n",
            "erDiagram\n  CUSTOMER ||--o{ ORDER : places\n  CUSTOMER {\n    string name\n  }\n",
            "gantt\n  dateFormat YYYY-MM-DD\n  section 進捗\n  要件確認 :a, 2026-01-05, 3d\n",
            "pie\n  title 構成比\n  \"承認\" : 70\n  \"保留\" : 30\n",
            "xychart horizontal\n  x-axis [一月, 二月]\n  bar [10, 20]\n",
            "xychart horizontal\n  x-axis [一月, 二月]\n  bar [10, 20]\n  line [7, 15 \"目標\"]\n",
            "xychart\n  x-axis \"経過秒\" 0 --> 10\n  line [10, 20 \"終了\"]\n",
            "xychart-beta\n  title 月別売上\n  x-axis [一月, 二月]\n  line [10, 20]\n",
            "ishikawa-beta\n  受付の遅延\n  手順\n    確認漏れ\n  設備\n    通知が届かない\n",
            "cynefin-beta\n  clear\n    \"手順が明確\"\n  clear --> chaotic : \"状況が変化\"\n",
            "zenuml\n  利用者->窓口.受付() {\n    return 完了\n  }\n",
        ];
        let body = diagrams.iter().map(|diagram| format!("```mermaid\n{diagram}```\n\n")).collect::<String>();
        let doc = open_markdown(body.as_bytes().to_vec()).expect("open document");
        let bytes = doc.source.save(&doc.presentation, Default::default()).expect("save docx");
        let reread = crate::read(&bytes).expect("read docx");
        let exported = export_markdown(reread.flow.as_ref().expect("document flow"), &reread.media);
        for diagram in &diagrams {
            assert!(exported.contains(&format!("```mermaid\n{diagram}```")), "DOCX lost {diagram}:\n{exported}");
        }
        let slides = open_markdown_presentation(format!("# 図\n\n{body}").into_bytes()).expect("open slides");
        let bytes = slides.source.save(&slides.presentation, Default::default()).expect("save pptx");
        let reread = crate::read(&bytes).expect("read pptx");
        let exported = export_presentation_markdown(&reread);
        for diagram in &diagrams {
            assert!(exported.contains(&format!("```mermaid\n{diagram}```")), "PPTX lost {diagram}:\n{exported}");
        }
    }

    #[test]
    fn mermaid_categories_remain_literal_in_office_chart_workbooks() {
        let source = r#"xychart
  x-axis ["Apr 2022", "003", "=1+1", "TRUE"]
  y-axis 0 --> 40
  line [10, 20, 30, 35]
"#;
        let markdown = format!("# 図\n\n```mermaid\n{source}```\n");
        let document = open_markdown(markdown.as_bytes().to_vec()).unwrap();
        let docx = document.source.save(&document.presentation, Default::default()).unwrap();
        let reread = crate::read(&docx).unwrap();
        let exported = export_markdown(reread.flow.as_ref().unwrap(), &reread.media);
        assert!(exported.contains(source), "{exported}");

        let slides = open_markdown_presentation(markdown.into_bytes()).unwrap();
        let pptx = slides.source.save(&slides.presentation, Default::default()).unwrap();
        let reread = crate::read(&pptx).unwrap();
        let exported = export_presentation_markdown(&reread);
        assert!(exported.contains(source), "{exported}");
    }

    #[test]
    fn horizontal_mermaid_bar_stays_native_after_pptx_save() {
        let markdown = b"# Chart\n\n```mermaid\nxychart horizontal\n  x-axis [A, B]\n  y-axis 0 --> 30\n  bar [10, 20]\n```\n";
        let opened = open_markdown_presentation(markdown.to_vec()).expect("open slides");
        let bytes = opened.source.save(&opened.presentation, Default::default()).expect("save pptx");
        let reread = crate::read(&bytes).expect("read pptx");
        assert!(reread.slides[0].shapes.iter().any(|shape| {
            let ShapeKind::Chart(chart) = &shape.kind else { return false };
            chart_value_range(chart) == Some((0.0, 30.0))
                && chart.groups.iter().any(|group| matches!(group.kind, ChartType::Bar { horizontal: true, .. }))
        }));
        assert!(export_presentation_markdown(&reread).contains("```mermaid\nxychart horizontal"));
    }

    #[test]
    fn pptx_markdown_tables_keep_rectangular_merges_and_header_options() {
        let input = r#"---
marp: true
---
# 見出し行なし

| <!-- pptx-no-header --> 結合 <!-- colspan:2 --> <!-- vmerge:start --> | | 一 |
| --- | --- | --- |
| <!-- colspan:2 --> <!-- vmerge:continue --> | | 二 |
| 左 | 中 | 右\|端 |

---

# 見出し行あり

| 見出し | 値 |
| --- | --- |
| 項目 | 12 |
"#;
        let pptx = import_markdown_to_pptx_bytes(input.as_bytes()).unwrap();
        let markdown = export_presentation_markdown(&crate::read(&pptx).unwrap());
        assert!(markdown.contains("<!-- pptx-no-header --> 結合 <!-- colspan:2 --> <!-- vmerge:start -->"));
        assert!(markdown.contains("<!-- colspan:2 --> <!-- vmerge:continue -->"));
        let rebuilt = crate::read(&import_markdown_to_pptx_bytes(markdown.as_bytes()).unwrap()).unwrap();
        let tables = rebuilt.slides.iter().flat_map(|slide| &slide.shapes).filter_map(|shape| {
            if let ShapeKind::Table(table) = &shape.kind { Some(table) } else { None }
        }).collect::<Vec<_>>();
        assert_eq!(tables.len(), 2);
        assert!(!tables[0].style_options.first_row);
        assert!(tables[1].style_options.first_row);
        let rows = &tables[0].rows;
        assert!(rows.iter().all(|row| row.cells.len() == 3));
        assert_eq!((rows[0].cells[0].column_span, rows[0].cells[0].row_span), (2, 2));
        assert!(rows[0].cells[1].merged && rows[1].cells[0].merged && rows[1].cells[1].merged);
        assert!(!rows[1].cells[2].merged);
        let text = rows[2].cells[2].text.paragraphs[0].runs.iter().map(|run| run.text.as_str()).collect::<String>();
        assert_eq!(text, "右|端");
    }

    #[test]
    fn pptx_markdown_keeps_frames_and_stack_when_text_is_edited() {
        let markdown = r#"---
marp: true
pptx_size: [9144000,6858000]
---

<!-- pptx-slide -->

<!-- pptx-shape:{"frame":[100,200,3000000,2200000],"preset":"ellipse","fill":[16711680,255]} -->

<!-- pptx-shape:{"frame":[700000,100000,1500000,1200000],"rotation":120000,"flip_h":true} -->

![Sample](data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+/a5sAAAAASUVORK5CYII=)

<!-- pptx-shape:{"frame":[900000,600000,3200000,1100000]} -->

Title

Second paragraph

<!-- pptx-shape:{"frame":[1000000,650000,2400000,900000]} -->

Front caption
"#;
        let initial = crate::read(&import_markdown_to_pptx_bytes(markdown.as_bytes()).unwrap()).unwrap();
        let edited = export_presentation_markdown(&initial).replace("Second paragraph", "Edited paragraph");
        let rebuilt = crate::read(&import_markdown_to_pptx_bytes(edited.as_bytes()).unwrap()).unwrap();
        assert_eq!(rebuilt.slide_size, EmuSize::new(9144000, 6858000));
        let shapes = &rebuilt.slides[0].shapes;
        assert_eq!(shapes.len(), 4);
        assert_eq!(shapes[0].frame, EmuRect::new(100, 200, 3000000, 2200000));
        assert!(matches!(&shapes[0].kind, ShapeKind::Auto(shape) if shape.geometry == ibis_doc_model::Geometry::Ellipse));
        assert!(matches!(shapes[1].kind, ShapeKind::Picture(_)));
        assert_eq!(shapes[1].frame, EmuRect::new(700000, 100000, 1500000, 1200000));
        assert_eq!(shapes[1].rotation, 120000);
        assert!(shapes[1].flip_h);
        assert_eq!(shapes[2].frame, EmuRect::new(900000, 600000, 3200000, 1100000));
        assert_eq!(shapes[2].text_body().unwrap().paragraphs[1].runs[0].text, "Edited paragraph");
        assert_eq!(shapes[3].frame, EmuRect::new(1000000, 650000, 2400000, 900000));
        assert_eq!(shapes[3].text_body().unwrap().paragraphs[0].runs[0].text, "Front caption");
    }

    #[test]
    fn obsidian_file_links_preserve_paths_aliases_and_unsupported_embeds() {
        let source = "[[手順]]、[[資料/手順#詳細|開く]]、![[資料/手順]]、`[[手順]]`。";
        let opened = open_markdown(source.as_bytes().to_vec()).unwrap();
        let flow = opened.presentation.flow.unwrap();
        let paragraphs = ibis_doc_model::flow_command::all_paragraphs(&flow);
        let links: Vec<_> = paragraphs[0].runs.iter().filter_map(|run| match &run.link {
            Some(Link::Url(url)) => Some(url.as_str()),
            _ => None,
        }).collect();
        assert_eq!(links, ["[[手順]]", "[[資料/手順#詳細]]"]);
        assert_eq!(export_markdown(&flow, &[]).trim(), source);
        let docx = import_markdown_to_docx_bytes(source.as_bytes()).unwrap();
        assert_eq!(export_docx_to_markdown(&docx).unwrap().trim(), source);
    }

    #[test]
    fn obsidian_in_document_links_resolve_without_explicit_bookmarks() {
        let source = "[[#Details]] / [[#日本語 見出し!|参照]] / [[#^block]] / ![[#Details]]\n\n# Details\n\n## 日本語 見出し!\n";
        let opened = open_markdown(source.as_bytes().to_vec()).unwrap();
        let doc = opened.presentation.flow.unwrap();
        let paragraphs = ibis_doc_model::flow_command::all_paragraphs(&doc);
        let targets: Vec<_> = paragraphs[0].runs.iter().filter_map(|run| {
            let Some(Link::Anchor(fragment)) = &run.link else { return None };
            heading_fragment(&doc, fragment)
        }).collect();
        assert_eq!(targets, [paragraphs[1].id, paragraphs[2].id]);
        let output = export_markdown(&doc, &[]);
        assert!(output.contains("[[#^block]]"), "{output}");
        assert!(output.contains("![[#Details]]"), "{output}");
        assert!(output.contains("[参照](#%E6"), "{output}");
    }

    #[test]
    fn markdown_reference_links_are_editable_and_round_trip_with_titles() {
        use ibis_doc_model::{FlowCommand, FlowPos};

        let source = concat!(
            "See [the **ticket**][Ticket ID].\n\n",
            "[Details][] and [details].\n\n",
            "[ticket id]: https://example.com/a_(b)?x=1&y=2 'Task \"details\"'\n",
            "[details]: #details \"Read more\"\n\n",
            "## Details\n",
        );
        let opened = open_markdown(source.as_bytes().to_vec()).unwrap();
        let mut flow = opened.presentation.flow.unwrap().as_ref().clone();
        let Block::Paragraph(paragraph) = &flow.body[0] else { panic!() };
        let links: Vec<_> = paragraph.runs.iter().filter_map(|run| run.link.as_ref()).collect();
        assert_eq!(links.len(), 2);
        for link in links {
            assert_eq!(link.external_url(), Some("https://example.com/a_(b)?x=1&y=2"));
            assert_eq!(link.title(), Some("Task \"details\""));
        }
        let Block::Paragraph(anchors) = &flow.body[1] else { panic!() };
        let links: Vec<_> = anchors.runs.iter().filter_map(|run| run.link.as_ref()).collect();
        assert_eq!(links.len(), 2);
        assert!(links.iter().all(|link| link.anchor() == Some("details") && link.title() == Some("Read more")));

        let id = paragraph.id;
        let changed = Link::Url("https://example.com/edited".to_owned()).with_title("Task \"details\"".to_owned());
        ibis_doc_model::flow_command::apply_to(&mut flow, FlowCommand::SetLink {
            from: FlowPos::new(id, 4),
            to: FlowPos::new(id, 14),
            link: Some(changed),
        }).unwrap();

        let saved = export_markdown(&flow, &[]);
        assert!(saved.contains(r#"[the **ticket**](<https://example.com/edited> "Task &quot;details&quot;")"#), "{saved}");
        assert!(!saved.contains("[ticket id]:") && !saved.contains(")[]"), "{saved}");
        let reopened = open_markdown(saved.as_bytes().to_vec()).unwrap();
        assert_eq!(export_presentation_to_markdown(&reopened.presentation).unwrap(), saved);

        let docx = import_markdown_to_docx_bytes(saved.as_bytes()).unwrap();
        let package = ibis_ooxml::Package::open(docx.clone()).unwrap();
        let document = String::from_utf8(package.read("word/document.xml").unwrap()).unwrap();
        assert!(document.contains(r#"w:tooltip="Task &quot;details&quot;""#), "{document}");
        assert_eq!(export_docx_to_markdown(&docx).unwrap(), saved);
    }

    #[test]
    fn markdown_retains_list_boundaries_through_markdown_and_docx() {
        let source = b"The number of windows is\n14. The number of doors is 6.\n\n14. Real first step\n\n15. Real second step\n16. Real third step\n\n- First bullet\n\n- Second bullet\n- Third bullet\n";
        let expected = "The number of windows is 14. The number of doors is 6.\n\n14. Real first step\n\n15. Real second step\n16. Real third step\n\n- First bullet\n\n- Second bullet\n- Third bullet\n";
        let opened = open_markdown(source.to_vec()).unwrap();
        let saved = export_presentation_to_markdown(&opened.presentation).unwrap();
        assert_eq!(saved, expected);
        let reopened = open_markdown(saved.as_bytes().to_vec()).unwrap();
        let flow = reopened.presentation.flow.as_deref().unwrap();
        assert!(matches!(&flow.body[0], Block::Paragraph(p) if p.list.is_none()));
        assert_eq!(export_presentation_to_markdown(&reopened.presentation).unwrap(), expected);
        let docx = import_markdown_to_docx_bytes(source).unwrap();
        assert_eq!(export_docx_to_markdown(&docx).unwrap(), expected);
    }

    #[test]
    fn markdown_retains_language_fence_under_the_same_list_item() {
        let source = "1. Prepare\n\n   Keep this note in step one.\n\n   ```sh\n   echo ready\n   ```\n\n2. Publish\n";
        let opened = open_markdown(source.as_bytes().to_vec()).unwrap();
        let saved = export_presentation_to_markdown(&opened.presentation).unwrap();
        assert_eq!(saved, source);
        let reopened = open_markdown(saved.as_bytes().to_vec()).unwrap();
        assert_eq!(export_presentation_to_markdown(&reopened.presentation).unwrap(), source);

        let docx = import_markdown_to_docx_bytes(saved.as_bytes()).unwrap();
        assert_eq!(export_docx_to_markdown(&docx).unwrap(), source);
    }

    #[test]
    fn markdown_retains_list_continuations_through_markdown_and_docx() {
        let input = b"10. First\n\n    More *details*.\n    Second line.\n\n        let x = 1;  \n          x\n\n11. Next\n\nOutside.\n";
        let opened = open_markdown(input.to_vec()).unwrap();
        let output = export_presentation_to_markdown(&opened.presentation).unwrap();
        assert!(output.contains("10. First\n\n    More *details*. Second line.\n\n    ```\n    let x = 1;  \n      x\n    ```\n\n11. Next"), "{output}");
        let docx = import_markdown_to_docx_bytes(output.as_bytes()).unwrap();
        let saved = export_docx_to_markdown(&docx).unwrap();
        assert_eq!(saved, output);
        let reopened = open_markdown(saved.as_bytes().to_vec()).unwrap();
        assert_eq!(export_presentation_to_markdown(&reopened.presentation).unwrap(), output);
    }

    #[test]
    fn markdown_retains_multiple_blocks_in_the_same_quote() {
        let source = "Before.\n\n> ## Notes\n>\n> First *paragraph*.\n>\n> Second paragraph.\n>\n> ```sh\n> echo ready\n> ```\n\nOutside.\n\n> Separate quote.\n";
        let opened = open_markdown(source.as_bytes().to_vec()).unwrap();
        let saved = export_presentation_to_markdown(&opened.presentation).unwrap();
        assert_eq!(saved, source);
        let reopened = open_markdown(saved.as_bytes().to_vec()).unwrap();
        assert_eq!(export_presentation_to_markdown(&reopened.presentation).unwrap(), source);
        let docx = import_markdown_to_docx_bytes(saved.as_bytes()).unwrap();
        assert_eq!(export_docx_to_markdown(&docx).unwrap(), source);
    }

    #[test]
    fn markdown_preserves_quoted_code_through_docx() {
        let source = b">     *literal*  \n>\n>       deeper\n\n>    prose\n";
        let docx = import_markdown_to_docx_bytes(source).unwrap();
        let output = export_docx_to_markdown(&docx).unwrap();
        assert_eq!(output.trim_end(), "> ```\n> *literal*  \n>\n>   deeper\n> ```\n\n> prose");
        let second = import_markdown_to_docx_bytes(output.as_bytes()).unwrap();
        assert_eq!(export_docx_to_markdown(&second).unwrap(), output);
    }

    #[test]
    fn markdown_preserves_indented_code_through_docx() {
        let source = b"# Heading\n\t*literal*  \n      \n        deeper\n    ```\n\nParagraph\n    continues\n\n1.  Item\n\n    - Nested\n";
        let docx = import_markdown_to_docx_bytes(source).unwrap();
        let output = export_docx_to_markdown(&docx).unwrap();
        assert!(output.contains("````\n*literal*  \n  \n    deeper\n```\n````"), "{output}");
        assert!(output.contains("Paragraph continues"), "{output}");
        assert!(output.contains("1.  Item\n\n    - Nested"), "{output}");
    }

    #[test]
    fn markdown_preserves_setext_headings_through_docx() {
        let source = b"Release *notes*\n   === \t\n\nTwo *emphasized\nlines*\n-\n\nParagraph\n\n---\n\nPlain\n- - -\n";
        let docx = import_markdown_to_docx_bytes(source).unwrap();
        let output = export_docx_to_markdown(&docx).unwrap();
        assert!(output.contains("# Release *notes*\n"), "{output}");
        assert!(output.contains("## Two *emphasized lines*\n"), "{output}");
        assert!(output.contains("Paragraph\n\n---"), "{output}");
        assert!(output.contains("Plain\n\n---"), "{output}");
    }

    #[test]
    fn markdown_preserves_nondefault_list_start_through_docx() {
        let source = b"3. Approve\n4. Publish\n\nA break.\n\n7. Review\n8. Archive\n\nAnother break.\n\n1. Reopen\n";
        let docx = import_markdown_to_docx_bytes(source).unwrap();
        let opened = crate::read_docx(&docx).unwrap();
        let doc = opened.flow.as_deref().unwrap();
        let numbers = ibis_doc_model::flow::list_labels(doc);
        let labels: Vec<_> = ibis_doc_model::flow_command::all_paragraphs(doc).iter()
            .filter_map(|paragraph| numbers.get(&paragraph.id).map(String::as_str)).collect();
        assert_eq!(labels, ["3.", "4.", "7.", "8.", "1."]);
        let markdown = export_presentation_to_markdown(&opened).unwrap();
        assert!(markdown.contains("3. Approve\n4. Publish"));
        assert!(markdown.contains("7. Review\n8. Archive"));
    }

    #[test]
    fn markdown_preserves_literal_heading_hashes_and_fence_contents() {
        assert_eq!(parse_atx_heading("#\tC#"), Some((1, "C#")));
        assert_eq!(parse_atx_heading("## Heading ###"), Some((2, "Heading")));
        assert!(is_horizontal_rule("*\t*\t*"));
        let source = b"~~~~\n```\n\n~~~~\n";
        let opened = open_markdown(source.to_vec()).unwrap();
        let output = export_presentation_to_markdown(&opened.presentation).unwrap();
        assert_eq!(output, "````\n```\n\n````\n");
        let docx = import_markdown_to_docx_bytes(b"```C++\nreturn 0;\n```\n").unwrap();
        let reopened = crate::read_docx(&docx).unwrap();
        assert_eq!(export_presentation_to_markdown(&reopened).unwrap(), "```C++\nreturn 0;\n```\n");
        let source = b"  ~~~ foo\\+bar\n x\n   y\n    ~~~\n  ~~~\n";
        let opened = open_markdown(source.to_vec()).unwrap();
        assert_eq!(export_presentation_to_markdown(&opened.presentation).unwrap(), "```foo+bar\nx\n y\n  ~~~\n```\n");
    }

    #[test]
    fn heading_fragments_resolve_bookmarks_escaped_text_and_duplicates() {
        let opened = open_markdown(b"# Overview {#custom}\n\n## Details!\n\n## Details\n\n## \xE6\xB3\xA8\xE8\xA8\x98\n\nJust text.\n".to_vec()).unwrap();
        let doc = opened.presentation.flow.unwrap();
        let paragraphs = ibis_doc_model::flow_command::all_paragraphs(&doc);
        for (fragment, index) in [("custom", 0), ("details", 1), ("details-1", 2), ("%E6%B3%A8%E8%A8%98", 3)] {
            assert_eq!(heading_fragment(&doc, fragment), Some(paragraphs[index].id));
        }
        assert_eq!(heading_fragment(&doc, "just-text"), None);
        assert_eq!(heading_fragment(&doc, "%FF"), None);
    }

    #[test]
    fn myst_explicit_reference_resolves_forward_only_to_unique_bookmarks() {
        let input = br#"See {ref}`Energy <eq_energy>`{ref}`Again <eq_energy>`, {ref}`Missing <missing>`, and {ref}`Duplicate <duplicate>`.

:::{math}
:label: eq_energy

E=mc^2
:::

## First {#duplicate}

## Second {#duplicate}
"#;
        let saved = import_markdown_to_docx_bytes(input).unwrap();
        let presentation = crate::read(&saved).unwrap();
        let paragraphs = ibis_doc_model::flow_command::all_paragraphs(presentation.flow.as_ref().unwrap());
        assert!(paragraphs[1].bookmarks.iter().any(|label| label == "eq_energy"));
        assert!(paragraphs[1].runs.iter().any(|run| matches!(run.kind, FlowRunKind::Math { display: true, .. })));
        let links: Vec<_> = paragraphs[0].runs.iter().filter_map(|run| run.link.as_ref()).collect();
        assert!(!links.is_empty() && links.iter().all(|link| **link == Link::Anchor("eq_energy".into())));
        let markdown = export_docx_to_markdown(&saved).unwrap();
        assert!(markdown.contains("Energy") && markdown.contains("Again") && markdown.contains("](#eq_energy)"), "{markdown}");
        assert!(flow_paragraph_plain_text(paragraphs[0]).contains("{ref}`Missing <missing>`"));
        assert!(flow_paragraph_plain_text(paragraphs[0]).contains("{ref}`Duplicate <duplicate>`"));
    }

    #[test]
    fn myst_figure_preserves_native_picture_alt_text_and_caption_bookmark() {
        let input = b"See {ref}`figure <fig_sample>`.\n\n```{figure} data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+/a5sAAAAASUVORK5CYII=\n:label: fig_sample\n:alt: Sample image\n:width: 80px\n:align: center\n\nA **caption**.\n```\n";
        let input = std::str::from_utf8(input).unwrap();
        let colon_fence = input.replace("```", ":::");
        for source in [input, colon_fence.as_str()] {
            let saved = import_markdown_to_docx_bytes(source.as_bytes()).unwrap();
            let markdown = export_docx_to_markdown(&saved).unwrap();
            assert!(markdown.contains("![Sample image](data:image/png"), "{markdown}");
            assert!(markdown.contains("A **caption**. {#fig_sample align=center}"), "{markdown}");
            assert!(markdown.contains("[figure](#fig_sample)"), "{markdown}");
        }
    }

    #[test]
    fn marp_heading_divider_uses_only_selected_levels_and_skips_code() {
        let body = "# First\n## Details\n```txt\n### Code\n```\n### Second\n\n---\n\n### Third\n";
        for metadata in [
            "---\nmarp: true\nheadingDivider: 1\n---\n<!-- headingDivider: [1, 3] -->\n",
            "---\nmarp: true\nheadingDivider:\n  - 1\n  - 3\n---\n",
        ] {
            let source = format!("{metadata}{body}");
            let deck = import_markdown_to_pptx_bytes(source.as_bytes()).unwrap();
            assert_eq!(crate::read(&deck).unwrap().slides.len(), 3);
        }
    }

    #[test]
    fn marp_pagination_respects_scope_and_keeps_editable_numbers_on_round_trip() {
        let source = br"---
marp: true
paginate: true
_paginate: skip
---

# Title

---

# First numbered

---

<!-- _paginate: hold -->

# Same number

---

<!-- paginate: false -->

# Hidden but counted

---

# Also hidden

---

<!-- paginate: true -->
<!-- notes: paginate: false -->

# Visible again
";
        let pptx = import_markdown_to_pptx_bytes(source).unwrap();
        let presentation = crate::read(&pptx).unwrap();
        let numbers = |deck: &Presentation| {
            let frame = marp::page_number_shape(1, deck.slide_size, ShapeId(1), None).frame;
            deck.slides.iter().map(|slide| {
                slide.shapes.iter().find(|shape| shape.frame == frame)
                    .and_then(|shape| shape.text_body())
                    .map(|body| body.paragraphs[0].runs[0].text.clone())
            }).collect::<Vec<_>>()
        };
        let expected = [None, Some("1".into()), Some("1".into()), None, None, Some("4".into())];
        assert_eq!(numbers(&presentation), expected);
        assert_eq!(presentation.slides[5].notes.trim(), "paginate: false");
        let markdown = export_presentation_markdown(&presentation);
        let rebuilt = import_markdown_to_pptx_bytes(markdown.as_bytes()).unwrap();
        assert_eq!(numbers(&crate::read(&rebuilt).unwrap()), expected);
    }

    #[test]
    fn marp_transitions_round_trip_on_the_correct_slide_boundary() {
        let markdown = br"---
marp: true
transition: fade
_transition: push 250ms
---

# Cover

---

# Overview

<!-- _transition: none -->

---

# Detail

<!-- notes: transition: this belongs in the speaker notes -->

---

<!-- transition: wipe 1.25s -->

# Comparison

---

# Result

---

<!-- _transition: fade 9s -->

# Last
";
        let transitions = |deck: &Presentation| {
            deck.slides.iter().map(|slide| {
                slide.transition.as_ref().map(|transition| (transition.effect.clone(), transition.duration))
            }).collect::<Vec<_>>()
        };
        let expected = [
            None,
            Some(("push".to_string(), 250)),
            None,
            Some(("fade".to_string(), 500)),
            Some(("wipe".to_string(), 1250)),
            Some(("wipe".to_string(), 1250)),
        ];
        let pptx = import_markdown_to_pptx_bytes(markdown).unwrap();
        let deck = crate::read(&pptx).unwrap();
        assert_eq!(transitions(&deck), expected);
        assert_eq!(deck.slides[2].notes, "transition: this belongs in the speaker notes");

        let exported = export_presentation_markdown(&deck);
        assert!(exported.contains("<!-- _transition: push 250ms -->"));
        assert!(exported.contains("<!-- _transition: fade 500ms -->"));
        assert!(exported.contains("<!-- _transition: wipe 1250ms -->"));
        let pptx = import_markdown_to_pptx_bytes(exported.as_bytes()).unwrap();
        assert_eq!(transitions(&crate::read(&pptx).unwrap()), expected);
    }

    #[test]
    fn marp_pptx_writes_powerpoint_compatible_notes_and_morph() {
        let markdown = br"---
marp: true
transition: fade 350ms
---

# Steps one through three

<!-- _transition: morph 650ms -->

:::notes
Introduce the six steps.
:::

---

# Steps four through six

---

# Next topic
";
        let bytes = import_markdown_to_pptx_bytes(markdown).unwrap();
        let package = ibis_ooxml::Package::open(bytes.clone()).unwrap();
        let theme_of = |master| {
            package.relationships(master).unwrap().into_iter()
                .find(|rel| rel.kind.ends_with("/theme"))
                .and_then(|rel| rel.target_part(master))
                .unwrap()
        };
        let slide_theme = theme_of("ppt/slideMasters/slideMaster1.xml");
        let notes_theme = theme_of("ppt/notesMasters/notesMaster1.xml");
        assert_ne!(notes_theme, slide_theme);
        assert!(package.contains(&notes_theme));
        assert_eq!(package.content_type(&notes_theme).unwrap().as_deref(),
            Some("application/vnd.openxmlformats-officedocument.theme+xml"));

        let mut reopened = crate::open(bytes).unwrap();
        let parts = reopened.source.slide_parts(&reopened.presentation);
        let part = parts[1].as_deref().unwrap();
        let morph_slide = String::from_utf8(package.read(part).unwrap()).unwrap();
        assert!(morph_slide.contains("<mc:AlternateContent xmlns:mc="), "{morph_slide}");
        assert!(morph_slide.contains(concat!(
            "<mc:Choice xmlns:p159=\"http://schemas.microsoft.com/office/powerpoint/2015/09/main\" Requires=\"p159\">",
            "<p:transition spd=\"med\" p14:dur=\"650\"><p159:morph option=\"byObject\"/>"
        )), "{morph_slide}");
        assert!(morph_slide.contains("<mc:Fallback><p:transition spd=\"med\"><p:fade/>"), "{morph_slide}");

        let slides = &mut reopened.presentation.slides;
        assert_eq!(slides[0].notes.trim(), "Introduce the six steps.");
        assert!(slides[0].transition.is_none());
        let fade = slides[2].transition.as_ref().unwrap();
        assert_eq!((fade.effect.as_str(), fade.duration), ("fade", 350));
        let morph = slides[1].transition.as_mut().unwrap();
        assert_eq!((morph.effect.as_str(), morph.duration), ("morph", 650));
        morph.duration = 850;
        let saved = reopened.source.save(&reopened.presentation, Default::default()).unwrap();
        let edited = crate::read(&saved).unwrap();
        let morph = edited.slides[1].transition.as_ref().unwrap();
        assert_eq!((morph.effect.as_str(), morph.duration), ("morph", 850));
    }

    #[test]
    fn marp_preserves_pptx_specific_transition_properties() {
        use ibis_doc_model::model::Transition;

        let mut deck = open_markdown_presentation(b"---\nmarp: true\n---\n# First\n---\n# Second".to_vec())
            .unwrap().presentation;
        deck.slides[0].transition = Some(Transition { duration: 350, ..Transition::new("fade") });
        deck.slides[1].transition = Some(Transition {
            direction: Some("byChar".into()),
            duration: 650,
            on_click: false,
            after: Some(2000),
            ..Transition::new("morph")
        });
        for slide in &mut deck.slides {
            slide.shape_names.insert(slide.shapes[0].id, "!!Highlight".into());
        }
        let exported = export_presentation_markdown(&deck);
        assert_eq!(exported.matches("<!-- pptx-transition:").count(), 2);
        let saved = crate::read(&import_markdown_to_pptx_bytes(exported.as_bytes()).unwrap()).unwrap();
        let first = saved.slides[0].transition.as_ref().unwrap();
        assert_eq!((&*first.effect, first.duration), ("fade", 350));
        assert_eq!(saved.slides[1].transition, deck.slides[1].transition);
        for slide in &saved.slides {
            assert_eq!(slide.shape_names.get(&slide.shapes[0].id).map(String::as_str), Some("!!Highlight"));
        }
    }

    #[test]
    fn marp_auto_layout_fits_narrow_slides_with_multiple_visuals() {
        let input = br"---
marp: true
size: 4:3
---

# Compare

Left-hand explanation.

| Name |
| ---- |
| First |

The context continues.

| Name |
| ---- |
| Second |
";
        let deck = crate::read(&import_markdown_to_pptx_bytes(input).unwrap()).unwrap();
        let slide = &deck.slides[0];
        let tables: Vec<_> = slide.shapes.iter()
            .filter(|shape| matches!(shape.kind, ShapeKind::Table(_)))
            .map(|shape| shape.frame).collect();
        assert_eq!(tables.len(), 2);
        assert!(tables[0].y + tables[0].height < tables[1].y);
        let title = slide.shapes[0].frame;
        assert!(title.y + title.height < tables[0].y);
        for shape in &slide.shapes {
            let frame = shape.frame;
            assert!(frame.x >= 0 && frame.y >= 0);
            assert!(frame.x + frame.width <= deck.slide_size.width, "{frame:?}");
            assert!(frame.y + frame.height <= deck.slide_size.height, "{frame:?}");
        }
    }

    #[test]
    fn marp_slide_colors_round_trip_with_local_and_persistent_scope() {
        let markdown = br"---
marp: true
backgroundColor: '#123'
color: '#fff'
paginate: true
---

# Cover

---

<!-- _backgroundColor: '#FFF' -->
<!-- _color: '#123456' -->

# Overview

---

<!-- backgroundColor: '#3a4' -->

# Detail

---

# Result
";
        let colors = |deck: &Presentation| {
            deck.slides.iter().map(|slide| {
                let Fill::Solid(background) = &slide.background else { panic!("expected solid background") };
                let text: Vec<_> = slide.shapes.iter().filter_map(|shape| shape.text_body())
                    .flat_map(|body| &body.paragraphs).flat_map(|paragraph| &paragraph.runs)
                    .filter(|run| !run.text.is_empty()).map(|run| run.style.color).collect();
                assert_eq!(text.len(), 2, "title and page number are visible and editable");
                assert_eq!(text[0], text[1]);
                (background.rgb, text[0])
            }).collect::<Vec<_>>()
        };
        let expected = [
            (Rgb(0x112233), Some(Rgb::WHITE)),
            (Rgb::WHITE, Some(Rgb(0x123456))),
            (Rgb(0x33aa44), Some(Rgb::WHITE)),
            (Rgb(0x33aa44), Some(Rgb::WHITE)),
        ];
        let pptx = import_markdown_to_pptx_bytes(markdown).unwrap();
        let deck = crate::read(&pptx).unwrap();
        assert_eq!(colors(&deck), expected);
        let exported = export_presentation_markdown(&deck);
        assert!(exported.contains("<!-- _backgroundColor: #112233 -->"));
        assert!(exported.contains("<!-- _color: #FFFFFF -->"));
        let pptx = import_markdown_to_pptx_bytes(exported.as_bytes()).unwrap();
        assert_eq!(colors(&crate::read(&pptx).unwrap()), expected);
    }

    #[test]
    fn marp_size_and_multiline_notes_survive_pptx_edits() {
        let input = br"---
marp: true
size: '16:9'
---

<!-- size: 4:3 -->

# First
## Details
# Same slide

<!--
theme: gaia
_paginate: false
-->

<!--
First speaker line.
---
Still a note.
-->

---

# Second

<!-- Second speaker note. -->
";
        let saved = import_markdown_to_pptx_bytes(input).unwrap();
        let mut opened = crate::open(saved).unwrap();
        assert_eq!(opened.presentation.slide_size, EmuSize::new(9144000, 6858000));
        assert_eq!(opened.presentation.slides.len(), 2);
        assert_eq!(opened.presentation.slides[0].notes, "First speaker line.\n---\nStill a note.");
        assert_eq!(opened.presentation.slides[1].notes, "Second speaker note.");
        opened.presentation.slides[0].notes.push_str("\nEdited in PPTX.");
        let title = opened.presentation.slides[0].shapes.iter_mut()
            .filter_map(|shape| shape.text_body_mut())
            .flat_map(|body| &mut body.paragraphs)
            .flat_map(|paragraph| &mut paragraph.runs)
            .find(|run| run.text == "First")
            .unwrap();
        title.text = "Edited title".into();

        let edited = opened.source.save(&opened.presentation, SaveOptions::default()).unwrap();
        let markdown = export_presentation_markdown(&crate::read(&edited).unwrap());
        assert!(markdown.contains("size: 4:3"));
        assert!(markdown.contains("Same slide"));
        assert!(markdown.contains("# Edited title"));
        assert!(markdown.contains("<!-- First speaker line."));
        let rebuilt = import_markdown_to_pptx_bytes(markdown.as_bytes()).unwrap();
        let presentation = crate::read(&rebuilt).unwrap();
        assert_eq!(presentation.slides.len(), 2);
        assert_eq!(presentation.slides[0].notes, "First speaker line.\n---\nStill a note.\nEdited in PPTX.");
        assert_eq!(presentation.slides[1].notes, "Second speaker note.");
        let single = b"---\nmarp: true\n---\n# One slide\n\n# Another heading\n";
        assert_eq!(open_markdown_presentation(single.to_vec()).unwrap().presentation.slides.len(), 1);
    }

    #[test]
    fn markdown_presentation_roundtrips_slides_mermaid_charts_and_tables() {
        let md = "\
# AI 連携ロードマップ
- Markdown ネイティブ対応
- pure-Rust Mermaid

<!-- notes: 表紙の補足メモ -->

---

# アーキテクチャ

```mermaid
flowchart LR
  MD[Markdown] --> Model[DocModel]
  Model --> PPTX[PPTX]
```

---

# 比較表とグラフ

| 項目 | 状況 |
| :--- | :--- |
| DOCX | 対応済み |
| PPTX | 対応済み |

```mermaid
pie
  title 構成比
  \"Rust\" : 100
```

```mermaid
xychart-beta
  title 売上
  x-axis [1月, 2月]
  line [3, 5]
```
";
        let opened = open_markdown_presentation(md.as_bytes().to_vec()).expect("open_markdown_presentation");
        let pres = &opened.presentation;
        assert_eq!(pres.slides.len(), 3, "expected 3 slides");
        assert!(pres.media.iter().any(|m| m.format == MediaFormat::Svg), "expected SVG from flowchart");

        let saved = opened.source.save(pres, Default::default()).expect("save pptx");
        let reread = crate::read(&saved).expect("reread pptx");
        assert_eq!(reread.slides.len(), 3);

        let exported = export_presentation_markdown(&reread);
        assert!(exported.contains("# AI 連携ロードマップ"), "exported:\n{exported}");
        assert!(exported.contains("---"));
        assert!(exported.contains("```mermaid\nflowchart LR"));
        assert!(exported.contains("| DOCX | 対応済み |"));
        assert!(exported.contains("```mermaid\npie"), "saved pptx should keep the pie fence:\n{exported}");
        assert!(exported.contains("```mermaid\nxychart-beta"), "saved pptx should keep the line fence:\n{exported}");
        assert!(!exported.contains("```chart\ntype: pie"));
        assert!(!exported.contains("```chart\ntype: line"));
    }

    #[test]
    fn mermaid_xychart_y_axis_range_reaches_native_chart_and_survives_docx() {
        let md = "\
```mermaid
xychart
  title Revenue
  x-axis [Jan, Feb, Mar]
  y-axis \"円\" 4000 --> 11000
  bar [5000, 6000, 7500]
```
";
        let value_range = |flow: &FlowDocument| -> Vec<(Option<f64>, Option<f64>)> {
            let mut out = Vec::new();
            for block in &flow.body {
                let Block::Paragraph(paragraph) = block else { continue };
                for run in &paragraph.runs {
                    let FlowRunKind::Shape(shape) = &run.kind else { continue };
                    let ShapeKind::Chart(chart) = &shape.kind else { continue };
                    for axis in chart.axes.iter().filter(|axis| axis.kind == AxisKind::Value) {
                        out.push((axis.min.map(|n| n.0), axis.max.map(|n| n.0)));
                    }
                }
            }
            out
        };
        let opened = open_markdown(md.as_bytes().to_vec()).expect("open_markdown");
        let pres = &opened.presentation;
        let flow = pres.flow.as_ref().expect("flow");
        assert_eq!(value_range(flow), vec![(Some(4000.0), Some(11000.0))]);
        let exported = export_markdown(flow, &pres.media);
        assert!(exported.contains("```mermaid\nxychart\n"), "{exported}");
        assert!(exported.contains("4000 --> 11000"), "{exported}");

        let saved = opened.source.save(pres, Default::default()).expect("save docx");
        let reread = crate::read(&saved).expect("reread docx");
        let reread_flow = reread.flow.as_ref().expect("flow");
        assert_eq!(value_range(reread_flow), vec![(Some(4000.0), Some(11000.0))]);
        let reread_md = export_markdown(reread_flow, &reread.media);
        assert!(reread_md.contains("4000 --> 11000"), "saved docx keeps the fence:\n{reread_md}");

        // Editing the axis range makes the fence stale, so the chart is written as a ```chart block.
        let mut edited = opened.presentation.clone();
        let flow = std::sync::Arc::make_mut(edited.flow.as_mut().expect("flow"));
        for block in &mut flow.body {
            let Block::Paragraph(paragraph) = block else { continue };
            for run in &mut paragraph.runs {
                let FlowRunKind::Shape(shape) = &mut run.kind else { continue };
                let ShapeKind::Chart(chart) = &mut shape.kind else { continue };
                for axis in chart.axes.iter_mut().filter(|axis| axis.kind == AxisKind::Value) {
                    axis.max = Some(Number(20000.0));
                }
            }
        }
        let edited_md = export_markdown(edited.flow.as_ref().unwrap(), &edited.media);
        assert!(!edited_md.contains("4000 --> 11000"), "{edited_md}");
    }

    #[test]
    fn mermaid_pie_legend_survives_office_roundtrip() {
        for (name, side, position) in [
            ("top", Side::Top, LegendPosition::Top),
            ("bottom", Side::Bottom, LegendPosition::Bottom),
            ("left", Side::Left, LegendPosition::Left),
            ("right", Side::Right, LegendPosition::Right),
        ] {
            let md = format!("```mermaid\n---\nconfig:\n  pie:\n    legendPosition: {name}\n---\npie\n  \"A\" : 1\n  \"B\" : 3\n```\n");
            let opened = open_markdown(md.as_bytes().to_vec()).unwrap();
            let saved = opened.source.save(&opened.presentation, Default::default()).unwrap();
            let reread = crate::read(&saved).unwrap();
            for pres in [&opened.presentation, &reread] {
                let flow = pres.flow.as_ref().unwrap();
                let Block::Paragraph(paragraph) = &flow.body[0] else { panic!("expected chart paragraph") };
                let FlowRunKind::Shape(shape) = &paragraph.runs[0].kind else { panic!("expected chart shape") };
                let ShapeKind::Chart(chart) = &shape.kind else { panic!("expected native chart") };
                let legend = chart.legend.as_ref().unwrap();
                assert_eq!(legend.side, side);
                assert_eq!(legend.source_position, Some(position));
                assert!(export_markdown(flow, &pres.media).contains(&format!("legendPosition: {name}")));
            }

            let deck = open_markdown_presentation(md.into_bytes()).unwrap();
            let saved = deck.source.save(&deck.presentation, Default::default()).unwrap();
            let reread = crate::read(&saved).unwrap();
            for pres in [&deck.presentation, &reread] {
                let chart = pres.slides.iter().flat_map(|slide| &slide.shapes).find_map(|shape| {
                    match &shape.kind {
                        ShapeKind::Chart(chart) => Some(chart),
                        _ => None,
                    }
                }).expect("native pie chart");
                let legend = chart.legend.as_ref().unwrap();
                assert_eq!(legend.side, side);
                assert_eq!(legend.source_position, Some(position));
            }
        }
    }

    #[test]
    fn mermaid_chart_config_reaches_native_charts() {
        let md = "\
```mermaid
---
config:
  pie:
    donutHole: 0.4
    highlightSlice: B
---
pie
  \"A\" : 1
  \"B\" : 3
```

```mermaid
---
config:
  xyChart:
    showDataLabel: true
  themeVariables:
    xyChart:
      plotColorPalette: '#ff0000, #00ff00'
---
xychart
  x-axis [a, b]
  bar [1, 2]
  line [2, 3]
```
";
        let opened = open_markdown(md.as_bytes().to_vec()).expect("open_markdown");
        let flow = opened.presentation.flow.as_ref().expect("flow");
        let charts: Vec<&Chart> = flow
            .body
            .iter()
            .filter_map(|b| match b {
                Block::Paragraph(p) => Some(p),
                _ => None,
            })
            .flat_map(|p| p.runs.iter())
            .filter_map(|run| match &run.kind {
                FlowRunKind::Shape(shape) => match &shape.kind {
                    ShapeKind::Chart(chart) => Some(&**chart),
                    _ => None,
                },
                _ => None,
            })
            .collect();
        assert_eq!(charts.len(), 2);
        let pie = &charts[0].groups[0];
        assert!(matches!(pie.kind, ChartType::Doughnut { hole: 40, .. }), "{:?}", pie.kind);
        assert_eq!(pie.series[0].point_explosions, vec![(1, 15)]);
        let xy = charts[1];
        let series: Vec<&Series> = xy.groups.iter().flat_map(|g| g.series.iter()).collect();
        assert_eq!(series.len(), 2);
        assert_eq!(series[0].fill, Fill::Solid(ibis_doc_model::Color::opaque(Rgb(0xff0000))));
        assert_eq!(series[1].stroke.as_ref().map(|s| s.color), Some(ibis_doc_model::Color::opaque(Rgb(0x00ff00))));
        assert!(series.iter().all(|s| s.labels.as_ref().is_some_and(|l| l.show_value)));
        // The fence (with its config) is still what is exported.
        let exported = export_markdown(flow, &opened.presentation.media);
        assert!(exported.contains("donutHole: 0.4") && exported.contains("plotColorPalette"), "{exported}");
    }

    #[test]
    fn mermaid_phase2_flowchart_fence_and_combo_chart_roundtrip() {
        let md = "\
```mermaid
flowchart TD
  A[\"一行<br>二行\"] --> B[(筒)]
```

```mermaid
xychart-beta
  title Mix
  x-axis [Jan, Feb]
  bar \"売上\" [10, 20]
  line \"目標\" [8, 18]
```
";
        let opened = open_markdown(md.as_bytes().to_vec()).expect("open_markdown");
        let pres = &opened.presentation;
        let flow = pres.flow.as_ref().expect("flow");
        let exported = export_markdown(flow, &pres.media);
        assert!(exported.contains("```mermaid\nflowchart TD"), "{exported}");
        assert!(exported.contains("一行<br>二行"), "{exported}");
        assert!(exported.contains("[(筒)]"), "{exported}");
        assert!(exported.contains("```mermaid\nxychart-beta"), "{exported}");

        let mut saw_combo = false;
        for block in &flow.body {
            let Block::Paragraph(paragraph) = block else { continue };
            for run in &paragraph.runs {
                let FlowRunKind::Shape(shape) = &run.kind else { continue };
                let ShapeKind::Chart(chart) = &shape.kind else { continue };
                let kinds: Vec<_> = chart.groups.iter().map(|group| group.kind).collect();
                assert!(
                    matches!(kinds.as_slice(), [ChartType::Bar { horizontal: false, .. }, ChartType::Line]),
                    "combo groups: {kinds:?}"
                );
                let names: Vec<_> = chart.groups.iter().flat_map(|group| &group.series).map(|series| series.name.as_str()).collect();
                assert_eq!(names, vec!["売上", "目標"]);
                saw_combo = true;
            }
        }
        assert!(saw_combo, "expected a bar+line chart");

        let saved = opened.source.save(pres, Default::default()).expect("save combo docx");
        let reread = crate::read(&saved).expect("reread combo docx");
        let reread_flow = reread.flow.as_ref().expect("flow");
        let reread_md = export_markdown(reread_flow, &reread.media);
        assert!(reread_md.contains("```mermaid\nxychart-beta"), "saved combo should keep the fence:\n{reread_md}");
        assert!(reread_md.contains("```mermaid\nflowchart TD"), "{reread_md}");
        let mut reread_combo = false;
        for block in &reread_flow.body {
            let Block::Paragraph(paragraph) = block else { continue };
            for run in &paragraph.runs {
                let FlowRunKind::Shape(shape) = &run.kind else { continue };
                let ShapeKind::Chart(chart) = &shape.kind else { continue };
                assert!(chart.groups.iter().any(|group| matches!(group.kind, ChartType::Bar { .. })));
                assert!(chart.groups.iter().any(|group| matches!(group.kind, ChartType::Line)));
                reread_combo = true;
            }
        }
        assert!(reread_combo, "reread docx should keep the combo groups");

        let slides = "\
# 複合

```mermaid
xychart-beta
  title Mix
  x-axis [Jan, Feb]
  bar \"売上\" [10, 20]
  line \"目標\" [8, 18]
```
";
        let opened = open_markdown_presentation(slides.as_bytes().to_vec()).expect("presentation");
        let saved = opened.source.save(&opened.presentation, Default::default()).expect("save combo pptx");
        let reread = crate::read(&saved).expect("reread combo pptx");
        let exported = export_presentation_markdown(&reread);
        assert!(exported.contains("```mermaid\nxychart-beta"), "{exported}");
        let slide_combo = reread.slides.iter().flat_map(|slide| &slide.shapes).any(|shape| {
            let ShapeKind::Chart(chart) = &shape.kind else { return false };
            chart.groups.iter().any(|group| matches!(group.kind, ChartType::Bar { .. }))
                && chart.groups.iter().any(|group| matches!(group.kind, ChartType::Line))
        });
        assert!(slide_combo, "slide copy should keep bar and line groups");
    }

    #[test]
    fn exports_workbook_sheets_to_markdown_tables() {
        let pres = crate::save::open(b"Name,Score,City\nAlice,95,Tokyo\nBob,88,Osaka\n".to_vec())
            .expect("open csv")
            .presentation;
        let md = export_presentation_to_markdown(&pres).expect("export workbook to markdown");
        assert!(md.contains("| Name | Score | City |"));
        assert!(md.contains("| Alice | 95 | Tokyo |"));
        assert!(md.contains("| Bob | 88 | Osaka |"));
    }

    #[test]
    fn markdown_workbook_roundtrips_tables_to_xlsx_and_back() {
        let md = "\
| Product | Qty | Price |
| :--- | ---: | ---: |
| Apple | 10 | 120 |
| Orange | 5 | 80 |
";
        let opened = open_markdown_workbook(md.as_bytes().to_vec()).expect("open_markdown_workbook");
        let saved = opened
            .source
            .save(&opened.presentation, Default::default())
            .expect("save xlsx");
        let reread = crate::read(&saved).expect("reread xlsx");
        let workbook = reread.workbook.as_deref().unwrap();
        assert_eq!(workbook.sheets.len(), 1);
        let blank = crate::open(crate::blank_file(crate::Kind::Workbook).unwrap()).unwrap();
        let default_tab = &blank.presentation.workbook.as_deref().unwrap().sheets[0];
        assert_eq!(workbook.sheets[0].name, default_tab.name);
        let exported = export_presentation_to_markdown(&reread).expect("export xlsx to markdown");
        assert!(exported.contains("| Product | Qty | Price |"));
        assert!(exported.contains("| Apple | 10 | 120 |"));
        assert!(exported.contains("| Orange | 5 | 80 |"));
    }

    #[test]
    fn is_workbook_markdown_detects_frontmatter_and_xlsx_sheet_markers() {
        let fm_wb = "---\ntype: workbook\n---\n\n| Item | Cost |\n| --- | ---: |\n| A | 10 |\n";
        assert!(is_workbook_markdown(fm_wb.as_bytes()));
        assert!(!is_presentation_markdown(fm_wb.as_bytes()));
        let opened = open_markdown_workbook(fm_wb.as_bytes().to_vec()).expect("open fm workbook");
        assert!(opened.presentation.workbook.is_some());

        let marker_wb = "<!-- xlsx-sheet \"Sales\" -->\n\n## Sales\n\n| Q | Rev |\n| --- | --- |\n| Q1 | 100 |\n";
        assert!(is_workbook_markdown(marker_wb.as_bytes()));

        let marp_doc = "---\nmarp: true\n---\n\n# Slide 1\n\n---\n\n# Slide 2\n";
        assert!(is_presentation_markdown(marp_doc.as_bytes()));
        assert!(!is_workbook_markdown(marp_doc.as_bytes()));

        let plain_doc = "# Note\n\n| A | B |\n| --- | --- |\n| 1 | 2 |\n";
        assert!(!is_workbook_markdown(plain_doc.as_bytes()));

        let fenced = "# Docs\n\n```markdown\n<!-- xlsx-sheet \"Fake\" -->\n```\n";
        assert!(!is_workbook_markdown(fenced.as_bytes()));
    }

    #[test]
    fn named_markdown_sheets_round_trip_in_order() {
        let input = r#"<!-- xlsx-sheet "売上" -->

## 売上

| 区分 | 金額 | 参照 |
| --- | --- | --- |
| 国内 | 42 | 5 <!-- xlsx-formula:"=Sheet1!B2" --> |

<!-- xlsx-sheet "Sheet1" -->

## Sheet1

| 区分 | 件数 |
| --- | --- |
| 海外 | 5 |

<!-- xlsx-sheet "空白" -->

## 空白
"#;
        let bytes = import_markdown_to_xlsx_bytes(input.as_bytes()).unwrap();
        let workbook = crate::read(&bytes).unwrap();
        let sheets = &workbook.workbook.as_ref().unwrap().sheets;
        assert_eq!(sheets.iter().map(|sheet| sheet.name.as_str()).collect::<Vec<_>>(), ["売上", "Sheet1", "空白"]);
        for (sheet, value) in sheets.iter().zip(["42", "5"]) {
            let slide = workbook.slide(sheet.slide.unwrap()).unwrap();
            let contents = ibis_doc_model::sheet_calc::sheet_of_slide(slide).unwrap();
            assert_eq!(contents.cell(1, 1).unwrap().text, value);
        }
        let first = workbook.slide(sheets[0].slide.unwrap()).unwrap();
        let first = ibis_doc_model::sheet_calc::sheet_of_slide(first).unwrap();
        assert_eq!(first.cell(1, 2).unwrap().formula.as_deref(), Some("Sheet1!B2"));
        let markdown = export_workbook_markdown(&workbook).unwrap();
        assert!(markdown.contains(r#"<!-- xlsx-sheet "空白" -->"#));
        let rebuilt = import_markdown_to_xlsx_bytes(markdown.as_bytes()).unwrap();
        assert_eq!(export_workbook_markdown(&crate::read(&rebuilt).unwrap()).unwrap(), markdown);
        assert!(import_markdown_to_xlsx_bytes(input.replace("空白", "売上").as_bytes()).is_err());
    }

    #[test]
    fn workbook_sheet_origin_retains_coordinates_and_empty_rows() {
        let input = br#"<!-- xlsx-sheet {"name":"Offset","origin":"B3"} -->

| Code | Amount |
| --- | --- |
| | |
| Local | 42 |
"#;
        let first = import_markdown_to_xlsx_bytes(input).unwrap();
        let markdown = export_workbook_markdown(&crate::read(&first).unwrap()).unwrap();
        assert!(markdown.contains(r#"<!-- xlsx-sheet {"name":"Offset","origin":"B3"} -->"#));
        let rebuilt = crate::read(&import_markdown_to_xlsx_bytes(markdown.as_bytes()).unwrap()).unwrap();
        let sheet = ibis_doc_model::sheet_calc::sheet_of_slide(&rebuilt.slides[0]).unwrap();
        assert_eq!(sheet.cell(2, 1).unwrap().text, "Code");
        assert!(sheet.cell(3, 1).is_none());
        assert_eq!(sheet.cell(4, 2).unwrap().text, "42");
        for origin in ["XFE3", "XFD3", "B1048576", "B0"] {
            let invalid = std::str::from_utf8(input).unwrap().replace("B3", origin);
            assert!(import_markdown_to_xlsx_bytes(invalid.as_bytes()).is_err(), "{origin}");
        }
    }

    #[test]
    fn workbook_ambiguous_text_cells_keep_their_type() {
        use ibis_doc_model::CellValue;
        let input = br#"<!-- xlsx-sheet {"name":"Types","origin":"B3"} -->

| Code | Count | Label | Flag |
| --- | --- | --- | --- |
| 0012 <!-- xlsx-text --> | 12 | TRUE <!-- xlsx-text --> | TRUE |
| 1,200 <!-- xlsx-text --> | 1200 | FALSE <!-- xlsx-text --> | FALSE |
"#;
        let bytes = import_markdown_to_xlsx_bytes(input).unwrap();
        let markdown = export_workbook_markdown(&crate::read(&bytes).unwrap()).unwrap();
        assert!(markdown.contains("| 0012 <!-- xlsx-text --> | 12 | TRUE <!-- xlsx-text --> | TRUE |"));
        let rebuilt = crate::read(&import_markdown_to_xlsx_bytes(markdown.as_bytes()).unwrap()).unwrap();
        let sheet = ibis_doc_model::sheet_calc::sheet_of_slide(&rebuilt.slides[0]).unwrap();
        for (row, expected) in [
            (3, [CellValue::Text("0012".into()), CellValue::Number(12.0), CellValue::Text("TRUE".into()), CellValue::Bool(true)]),
            (4, [CellValue::Text("1,200".into()), CellValue::Number(1200.0), CellValue::Text("FALSE".into()), CellValue::Bool(false)]),
        ] {
            for (column, value) in (1..).zip(expected) {
                assert_eq!(sheet.cell(row, column).unwrap().value, value);
            }
        }
    }

    #[test]
    fn workbook_number_formats_and_date_system_round_trip() {
        let body = r##"<!-- xlsx-sheet "Formats" -->

| Percentage | Currency | Grouping | Date | Custom |
| --- | --- | --- | --- | --- |
| 25% <!-- xlsx-number:0.25 --> <!-- xlsx-format:"0%" --> | \$1,234.50 <!-- xlsx-number:1234.5 --> <!-- xlsx-format:"$#,##0.00" --> | 1,000 <!-- xlsx-format:"#,##0" --> <!-- xlsx-formula:"=500*2" --> | 2025-01-01 <!-- xlsx-number:45000 --> <!-- xlsx-format:"yyyy-mm-dd" --> | 5 <!-- xlsx-format:"0\u0022a\u007cb-\u002dc\u0022" --> |
"##;
        for date1904 in [false, true] {
            let input = if date1904 { format!("{XLSX_1904_MARKER}\n{body}") } else { body.to_owned() };
            let first = crate::read(&import_markdown_to_xlsx_bytes(input.as_bytes()).unwrap()).unwrap();
            let markdown = export_workbook_markdown(&first).unwrap();
            assert_eq!(markdown.starts_with(XLSX_1904_MARKER), date1904);
            let rebuilt = crate::read(&import_markdown_to_xlsx_bytes(markdown.as_bytes()).unwrap()).unwrap();
            assert_eq!(rebuilt.workbook.as_ref().unwrap().date1904, date1904);
            let sheet = ibis_doc_model::sheet_calc::sheet_of_slide(&rebuilt.slides[0]).unwrap();
            for (column, (value, format)) in [
                (0.25, "0%"),
                (1234.5, "$#,##0.00"),
                (1000.0, "#,##0"),
                (45000.0, "yyyy-mm-dd"),
                (5.0, r#"0"a|b--c""#),
            ].into_iter().enumerate() {
                let cell = sheet.cell(1, column as u32).unwrap();
                assert_eq!(cell.value, ibis_doc_model::CellValue::Number(value));
                assert_eq!(sheet.styles[cell.style as usize].number_format, format);
            }
            assert_eq!(sheet.cell(1, 0).unwrap().text, "25%");
            assert_eq!(sheet.cell(1, 2).unwrap().formula.as_deref(), Some("500*2"));
            assert_eq!(sheet.cell(1, 3).unwrap().text, if date1904 { "2027-03-16" } else { "2023-03-15" });
        }
    }

    #[test]
    fn formatted_workbook_numbers_keep_their_stored_values() {
        use ibis_doc_model::CellValue;
        let bytes = import_markdown_to_xlsx_bytes(br#"<!-- xlsx-sheet "Numbers" -->

| Percentage | Rounded | Tiny | Plain |
| --- | --- | --- | --- |
| 0.25 | 1.234 | 1e-8 | 12 |
"#).unwrap();
        let mut workbook = crate::read(&bytes).unwrap();
        let ShapeKind::Sheet(sheet) = &mut workbook.slides[0].shapes[0].kind else {
            panic!("expected a sheet");
        };
        let sheet = Arc::make_mut(sheet);
        let mut cells = sheet.cells.to_vec();
        for (cell, display) in cells.iter_mut().filter(|cell| cell.row == 1)
            .zip(["25%", "1.23", "0.00", "12"])
        {
            cell.text = display.into();
        }
        sheet.cells = cells.into();

        let markdown = export_workbook_markdown(&workbook).unwrap();
        assert!(markdown.contains("| 25% <!-- xlsx-number:0.25 --> | 1.23 <!-- xlsx-number:1.234 --> | 0.00 <!-- xlsx-number:0.00000001 --> | 12 |"));
        let rebuilt = crate::read(&import_markdown_to_xlsx_bytes(markdown.as_bytes()).unwrap()).unwrap();
        let sheet = ibis_doc_model::sheet_calc::sheet_of_slide(&rebuilt.slides[0]).unwrap();
        for (column, value) in (0..).zip([0.25, 1.234, 1e-8, 12.0]) {
            assert_eq!(sheet.cell(1, column).unwrap().value, CellValue::Number(value));
        }
        assert!(import_markdown_to_xlsx_bytes(markdown.replace("xlsx-number:0.25", "xlsx-number:NaN").as_bytes()).is_err());
    }

    #[test]
    fn workbook_hidden_cells_leave_empty_slots_without_exporting_their_contents() {
        let bytes = import_markdown_to_xlsx_bytes(br#"<!-- xlsx-sheet {"name":"Visible","origin":"B3"} -->

| H1 | HIDDEN_COL | H3 |
| --- | --- | --- |
| HIDDEN_ROW | HIDDEN_BOTH | HIDDEN_ROW |
| Left | HIDDEN_COL | Right |
"#).unwrap();
        let mut workbook = crate::read(&bytes).unwrap();
        let ShapeKind::Sheet(sheet) = &mut workbook.slides[0].shapes[0].kind else {
            panic!("expected a sheet");
        };
        let sheet = Arc::make_mut(sheet);
        sheet.hidden_rows.insert(3, sheet.default_row);
        sheet.hidden_columns.insert(2, sheet.default_column);

        sheet.hidden_rows.insert(7, sheet.default_row);
        sheet.hidden_rows.insert(8, sheet.default_row);
        sheet.validations.push(ibis_doc_model::Validation {
            ranges: vec![
                ibis_doc_model::CellRange {
                    first_row: 2, first_column: 1, last_row: 4, last_column: 3,
                },
                ibis_doc_model::CellRange {
                    first_row: 9, first_column: 4, last_row: 9, last_column: 4,
                },
            ],
            formula1: Some("PRIVATE_VALIDATION_EXPRESSION".into()),
            ..Default::default()
        });
        let book = Arc::make_mut(workbook.workbook.as_mut().unwrap());
        let mut hidden = book.sheets[0].clone();
        hidden.name = "非表示".into();
        hidden.state = ibis_doc_model::SheetState::VeryHidden;
        book.sheets.push(hidden);

        let ai = export_ai_workbook(&workbook).unwrap();
        assert_eq!(ai["diagnostics"].as_array().unwrap()[2..], [
            serde_json::json!({"code": "hidden_rows_omitted", "source": {"sheet": "Visible", "ranges": ["4:4", "8:9"]}}),
            serde_json::json!({"code": "hidden_columns_omitted", "source": {"sheet": "Visible", "ranges": ["C:C"]}}),
            serde_json::json!({"code": "data_validation_omitted", "source": {"sheet": "Visible", "ranges": ["B3:D5", "E10"]}}),
            serde_json::json!({"code": "hidden_sheet_omitted", "source": {"sheet": "非表示"}}),
        ]);
        assert!(!ai.to_string().contains("PRIVATE_VALIDATION_EXPRESSION"));
        let markdown = ai["markdown"].as_str().unwrap();
        assert!(!markdown.contains("HIDDEN"));
        assert!(markdown.contains("| H1 |  | H3 |"));
        assert!(markdown.contains("|  |  |  |"));
        assert!(markdown.contains("| Left |  | Right |"));
        assert!(ai["cells"].as_array().unwrap().iter().all(|cell|
            cell["source"]["row"] != 4 && cell["source"]["column"] != 3
        ));

        let rebuilt = crate::read(&import_markdown_to_xlsx_bytes(markdown.as_bytes()).unwrap()).unwrap();
        let sheet = ibis_doc_model::sheet_calc::sheet_of_slide(&rebuilt.slides[0]).unwrap();
        assert_eq!(sheet.cell(4, 3).unwrap().text, "Right");
        assert!(sheet.cell(3, 1).is_none());
        assert!(sheet.cell(4, 2).is_none());
    }

    #[test]
    fn workbook_defined_names_preserve_scope_and_relative_formulas() {
        let input = r#"<!-- xlsx-date-system:1904 -->
<!-- xlsx-defined-names [{"name":"Choices","formula":"'選択肢'!$A$1:$A$2"},{"name":"LocalName","sheet":"入力","formula":"A1"},{"name":"InternalValue","sheet":"選択肢","formula":"17","hidden":true},{"name":"Label","formula":"\"A-->B\""}] -->

<!-- xlsx-sheet {"name":"選択肢","state":"hidden"} -->

| 内製 |
| --- |
| 外注 |

<!-- xlsx-sheet {"name":"入力","validations":[{"ranges":["B1"],"type":"list","operator":"between","formula1":"Choices","allowBlank":true,"dropdown":true}]} -->

| 名前付き参照 |
| --- |
| 値 <!-- xlsx-formula:"=LocalName" --> |
"#;
        let bytes = import_markdown_to_xlsx_bytes(input.as_bytes()).unwrap();
        let original = crate::read(&bytes).unwrap();
        let book = original.workbook.as_deref().unwrap();
        assert!(book.date1904);
        assert_eq!(book.names.len(), 4);
        assert_eq!(book.names[1].sheet, Some(1));
        assert_eq!(book.names[1].formula, "A1");
        assert_eq!(book.names[2].sheet, Some(0));
        assert!(book.names[2].hidden);
        let ai = export_ai_source(&bytes).unwrap();
        assert!(!ai.to_string().contains("InternalValue"));
        assert!(ai["diagnostics"].as_array().unwrap().contains(
            &serde_json::json!({"code": "defined_names_omitted", "count": 4}),
        ));

        let options = WorkbookMarkdownOptions { include_defined_names: true, ..Default::default() };
        let partial = export_workbook_markdown_with_options(&original, options).unwrap();
        let partial = crate::read(&import_markdown_to_xlsx_bytes(partial.as_bytes()).unwrap()).unwrap();
        let scoped = &partial.workbook.as_deref().unwrap().names;
        assert_eq!(scoped.len(), 3);
        assert_eq!(scoped[1].sheet, Some(0));
        assert_eq!(scoped[1].formula, "A1");
        assert!(workbook_markdown_omissions(&original, options).contains(
            &serde_json::json!({"code": "defined_names_omitted", "count": 1}),
        ));

        let options = WorkbookMarkdownOptions { include_hidden_sheets: true, include_validations: true, ..options };
        let markdown = export_workbook_markdown_with_options(&original, options).unwrap();
        assert!(workbook_markdown_omissions(&original, options).is_empty());
        assert!(markdown.contains(r"A-\u002d\u003eB"));
        let rebuilt = crate::read(&import_markdown_to_xlsx_bytes(markdown.as_bytes()).unwrap()).unwrap();
        assert_eq!(rebuilt.workbook.as_deref().unwrap().names, book.names);
        let sheet = ibis_doc_model::sheet_calc::sheet_of_slide(&rebuilt.slides[0]).unwrap();
        assert_eq!(sheet.validations[0].formula1.as_deref(), Some("Choices"));
        assert!(import_markdown_to_xlsx_bytes(input.replace(r#""sheet":"入力""#, r#""sheet":"存在しない""#).as_bytes()).is_err());
        assert!(import_markdown_to_xlsx_bytes(input.replace(r#""name":"Label""#, r#""name":"choices""#).as_bytes()).is_err());
    }

    #[test]
    fn workbook_hidden_sheets_round_trip_with_explicit_markdown_export() {
        use ibis_doc_model::SheetState;

        let input = r#"<!-- xlsx-sheet {"name":"内訳","state":"hidden","origin":"C4","hiddenRows":["5:5"]} -->

| 10 <!-- xlsx-number:10 --> |
| --- |
| PRIVATE_ROW |

<!-- xlsx-sheet "集計" -->

| 10 <!-- xlsx-formula:"=内訳!C4" --> |
| --- |

<!-- xlsx-sheet {"name":"保管","state":"veryHidden"} -->

| PRIVATE_SHEET |
| --- |
"#;
        let opened = open_markdown_workbook(input.as_bytes().to_vec()).unwrap();
        let book = opened.presentation.workbook.as_deref().unwrap();
        assert_eq!(book.active_tab, 1);
        assert_eq!(opened.presentation.slides.len(), 1);
        assert_eq!(book.sheets.iter().map(|sheet| (&*sheet.name, sheet.state)).collect::<Vec<_>>(), [
            ("内訳", SheetState::Hidden), ("集計", SheetState::Visible), ("保管", SheetState::VeryHidden),
        ]);
        let bytes = opened.source.save(&opened.presentation, SaveOptions::default()).unwrap();
        let ai = export_ai_source(&bytes).unwrap();
        assert!(!ai.to_string().contains("PRIVATE"));
        assert!(!ai["markdown"].as_str().unwrap().contains(r#""state":"hidden""#));

        let options = WorkbookMarkdownOptions { include_hidden_sheets: true, ..Default::default() };
        let partial = export_workbook_markdown_with_options(&opened.presentation, options).unwrap();
        assert!(!partial.contains("PRIVATE_ROW"));
        assert!(partial.contains("PRIVATE_SHEET"));
        let diagnostics = workbook_markdown_omissions(&opened.presentation, options);
        assert_eq!(diagnostics, [serde_json::json!({
            "code": "hidden_rows_omitted", "source": {"sheet": "内訳", "ranges": ["5:5"]},
        })]);
        let options = WorkbookMarkdownOptions { include_hidden_axes: true, ..options };
        let markdown = export_workbook_markdown_with_options(&opened.presentation, options).unwrap();
        assert!(workbook_markdown_omissions(&opened.presentation, options).is_empty());
        assert!(markdown.contains("PRIVATE_ROW"));
        let edited = markdown.replace("PRIVATE_SHEET", "編集済み");
        let bytes = import_markdown_to_xlsx_bytes(edited.as_bytes()).unwrap();
        let rebuilt = crate::read(&bytes).unwrap();
        let book = rebuilt.workbook.as_deref().unwrap();
        assert_eq!(book.active_tab, 1);
        assert_eq!(book.sheets[0].state, SheetState::Hidden);
        assert!(book.sheets[0].hidden.as_deref().unwrap().hidden_rows.contains_key(&4));
        assert_eq!(book.sheets[2].state, SheetState::VeryHidden);
        assert_eq!(book.sheets[2].hidden.as_deref().unwrap().cell(0, 0).unwrap().text, "編集済み");
        let summary = ibis_doc_model::sheet_calc::sheet_of_slide(&rebuilt.slides[0]).unwrap();
        assert_eq!(summary.cell(0, 0).unwrap().formula.as_deref(), Some("内訳!C4"));
        assert!(import_markdown_to_xlsx_bytes(br#"<!-- xlsx-sheet {"name":"Sheet1","state":"hidden"} -->"#).is_err());
        assert!(import_markdown_to_xlsx_bytes(br#"<!-- xlsx-sheet {"name":"Sheet1","state":"private"} -->"#).is_err());
    }

    #[test]
    fn workbook_hidden_axes_round_trip_with_explicit_markdown_export() {
        let input = r#"<!-- xlsx-sheet {"name":"入力","origin":"B3","hiddenRows":["4:4","10000:10001"],"hiddenColumns":["C:C","XFC:XFD"]} -->

| Key | HIDDEN_COLUMN | Visible |
| --- | --- | --- |
| HIDDEN_ROW | HIDDEN_FORMULA <!-- xlsx-formula:"=1+2" --> | HIDDEN_ROW |
| Key | HIDDEN_COLUMN | Visible |

<!-- xlsx-sheet {"name":"空","hiddenRows":["9:9"],"hiddenColumns":["F:F"]} -->
"#;
        let bytes = import_markdown_to_xlsx_bytes(input.as_bytes()).unwrap();
        let original = crate::read(&bytes).unwrap();
        let ai = export_ai_source(&bytes).unwrap();
        assert!(!ai.to_string().contains("HIDDEN"));
        assert_eq!(ai["diagnostics"].as_array().unwrap().len(), 6);
        let options = WorkbookMarkdownOptions { include_hidden_axes: true, ..Default::default() };
        assert!(workbook_markdown_omissions(&original, options).is_empty());
        let markdown = export_workbook_markdown_with_options(&original, options).unwrap();
        assert!(markdown.contains(r#""hiddenRows":["4:4","10000:10001"]"#));
        assert!(markdown.contains(r#""hiddenColumns":["C:C","XFC:XFD"]"#));
        assert!(markdown.contains("HIDDEN_ROW"));
        assert!(markdown.contains("HIDDEN_COLUMN"));
        let bytes = import_markdown_to_xlsx_bytes(markdown.as_bytes()).unwrap();
        let rebuilt = crate::read(&bytes).unwrap();
        let sheet = ibis_doc_model::sheet_calc::sheet_of_slide(&rebuilt.slides[0]).unwrap();
        assert_eq!(sheet.hidden_rows.keys().copied().collect::<Vec<_>>(), [3, 9999, 10000]);
        assert_eq!(sheet.hidden_columns.keys().copied().collect::<Vec<_>>(), [2, 16382, 16383]);
        assert_eq!(sheet.cell(3, 1).unwrap().text, "HIDDEN_ROW");
        assert_eq!(sheet.cell(2, 2).unwrap().text, "HIDDEN_COLUMN");
        assert_eq!(sheet.cell(3, 2).unwrap().formula.as_deref(), Some("1+2"));
        let empty = ibis_doc_model::sheet_calc::sheet_of_slide(&rebuilt.slides[1]).unwrap();
        assert!(empty.cells.is_empty());
        assert!(empty.hidden_rows.contains_key(&8));
        assert!(empty.hidden_columns.contains_key(&5));
        assert!(import_markdown_to_xlsx_bytes(input.replace("XFC:XFD", "XFC:XFE").as_bytes()).is_err());
        assert!(import_markdown_to_xlsx_bytes(input.replace("10000:10001", "4:10001").as_bytes()).is_err());
    }

    #[test]
    fn workbook_validation_rules_round_trip_with_explicit_markdown_export() {
        let list = serde_json::json!({
            "ranges": ["C4:C7", "E9", "G1:G1048576"],
            "type": "list", "operator": "between",
            "formula1": "\"内製,外注\"", "allowBlank": true, "dropdown": false,
            "prompt": ["区分", "選択してください -->"],
            "error": ["warning", "確認", "一覧から選択してください"],
        });
        let number = serde_json::json!({
            "ranges": ["J2:J4"], "type": "whole", "operator": "notBetween",
            "formula1": "1", "formula2": "10", "allowBlank": false, "dropdown": true,
        });
        let first = serde_json::json!({"name": "入力", "origin": "C3", "validations": [list]});
        let second = serde_json::json!({"name": "予備", "validations": [number]});
        let source = format!(
            "<!-- xlsx-sheet {} -->\n\n| 見出し |\n| --- |\n| 内製 |\n\n<!-- xlsx-sheet {second} -->\n",
            first.to_string().replace("--", r"-\u002d"),
        );

        let bytes = import_markdown_to_xlsx_bytes(source.as_bytes()).unwrap();
        let original = crate::read(&bytes).unwrap();
        let rules = |workbook: &Presentation| {
            workbook.slides.iter().map(|slide| {
                ibis_doc_model::sheet_calc::sheet_of_slide(slide).unwrap().validations.clone()
            }).collect::<Vec<_>>()
        };
        assert_eq!(rules(&original), vec![
            vec![parse_markdown_validation(&list).unwrap()],
            vec![parse_markdown_validation(&number).unwrap()],
        ]);

        let plain = export_workbook_markdown(&original).unwrap();
        assert!(!plain.contains("validations"));
        assert!(!plain.contains("一覧から選択してください"));
        let options = WorkbookMarkdownOptions { include_validations: true, ..Default::default() };
        assert_eq!(workbook_markdown_omissions(&original, Default::default()).len(), 2);
        assert!(workbook_markdown_omissions(&original, options).is_empty());
        let ai = export_ai_source(&bytes).unwrap();
        assert_eq!(ai["markdown"], plain);
        assert!(!ai.to_string().contains("一覧から選択してください"));

        let exported = export_workbook_markdown_with_options(&original, options).unwrap();
        assert!(exported.contains(r"選択してください -\u002d\u003e"));
        let edited = exported.replace("| 内製 |", "| 外注 |");
        let rebuilt = crate::read(&import_markdown_to_xlsx_bytes(edited.as_bytes()).unwrap()).unwrap();
        assert_eq!(rules(&rebuilt), rules(&original));
        let sheet = ibis_doc_model::sheet_calc::sheet_of_slide(&rebuilt.slides[0]).unwrap();
        assert_eq!(sheet.cell(3, 2).unwrap().text, "外注");
        assert!(import_markdown_to_xlsx_bytes(exported.replace("G1:G1048576", "G1:G1048577").as_bytes()).is_err());
    }

    #[test]
    fn workbook_formulas_round_trip_and_recalculate_across_sheets() {
        use ibis_doc_model::{CellValue, sheet_calc::{BookView, sheet_of_slide}};
        let input = r#"<!-- xlsx-sheet {"name":"売上","origin":"C3"} -->

| 金額 |
| --- |
| 2 |
| 3 |
| 5 <!-- xlsx-formula:"=SUM($C$4:C5)" --> |

<!-- xlsx-sheet "集計" -->

| 合計 | 文字列 |
| --- | --- |
| 5 <!-- xlsx-formula:"='売上'!C6" --> | a <!-- xlsx-formula:"=LEFT(\"a\u007cb\",1)" --> |
"#;
        let bytes = import_markdown_to_xlsx_bytes(input.as_bytes()).unwrap();
        let markdown = export_workbook_markdown(&crate::read(&bytes).unwrap()).unwrap();
        assert!(markdown.contains(r#"5 <!-- xlsx-formula:"='売上'!C6" -->"#));
        let mut rebuilt = crate::read(&import_markdown_to_xlsx_bytes(markdown.as_bytes()).unwrap()).unwrap();
        let summary = sheet_of_slide(&rebuilt.slides[1]).unwrap();
        assert_eq!(summary.cell(1, 0).unwrap().formula.as_deref(), Some("'売上'!C6"));
        assert_eq!(summary.cell(1, 1).unwrap().formula.as_deref(), Some(r#"LEFT("a|b",1)"#));
        assert_eq!(summary.cell(1, 0).unwrap().value, CellValue::Number(5.0));

        let ShapeKind::Sheet(sheet) = &mut rebuilt.slides[0].shapes[0].kind else {
            panic!("expected a sheet");
        };
        let sheet = Arc::make_mut(sheet);
        let mut cells = sheet.cells.to_vec();
        cells.iter_mut().find(|cell| (cell.row, cell.column) == (3, 2)).unwrap().value = CellValue::Number(7.0);
        sheet.cells = cells.into();
        let recalculated = BookView::new(&rebuilt).recalculate(&[(0, 3, 2)]);
        for position in [(0, 5, 2), (1, 1, 0)] {
            assert!(recalculated.iter().any(|cell| cell.cell == position && cell.value == CellValue::Number(10.0)));
        }
    }

    #[test]
    fn workbook_fixed_arrays_round_trip_without_dynamic_metadata() {
        let input = r#"<!-- xlsx-sheet {"name":"配列","origin":"C3"} -->

| 1 | 3 <!-- xlsx-formula:{"formula":"=C3:C4*3","fixedArray":"D4"} --> |
| --- | --- |
| 2 | 6 |

<!-- xlsx-sheet "単一" -->

| 3 <!-- xlsx-formula:{"formula":"=SUM({1,2})","fixedArray":"A1"} --> |
| --- |
"#;
        let bytes = import_markdown_to_xlsx_bytes(input.as_bytes()).unwrap();
        let workbook = crate::read(&bytes).unwrap();
        let sheet = ibis_doc_model::sheet_calc::sheet_of_slide(&workbook.slides[0]).unwrap();
        assert_eq!(sheet.fixed_arrays[&(2, 3)], ibis_doc_model::CellRange {
            first_row: 2, first_column: 3, last_row: 3, last_column: 3,
        });
        assert!(sheet.spills.is_empty());
        let package = ibis_ooxml::Package::open(bytes.clone()).unwrap();
        let xml = String::from_utf8(package.read("xl/worksheets/sheet1.xml").unwrap()).unwrap();
        assert!(xml.contains(r#"t="array" ref="D3:D4""#));
        assert!(!xml.contains(r#" cm="#));
        let markdown = export_workbook_markdown(&workbook).unwrap();
        assert!(markdown.contains(r#"xlsx-formula:{"fixedArray":"D4","formula":"=C3:C4*3"}"#));
        assert!(markdown.contains(r#""fixedArray":"A1""#));
        let rebuilt = crate::read(&import_markdown_to_xlsx_bytes(markdown.as_bytes()).unwrap()).unwrap();
        let rebuilt = ibis_doc_model::sheet_calc::sheet_of_slide(&rebuilt.slides[0]).unwrap();
        assert_eq!(rebuilt.fixed_arrays, sheet.fixed_arrays);
        assert_eq!(rebuilt.cell(3, 3).unwrap().value, ibis_doc_model::CellValue::Number(6.0));
        assert!(import_markdown_to_xlsx_bytes(input.replace(r#""fixedArray":"D4""#, r#""fixedArray":"C4""#).as_bytes()).is_err());
        assert!(import_markdown_to_xlsx_bytes(input.replace("| 2 | 6 |", r#"| 2 | 6 <!-- xlsx-formula:"=2*3" --> |"#).as_bytes()).is_err());
    }

    #[test]
    fn workbook_dynamic_formulas_round_trip_with_spill_ranges() {
        use ibis_doc_model::{CellError, CellRange, CellValue, sheet_calc::sheet_of_slide};

        let input = r#"<!-- xlsx-sheet {"name":"配列","origin":"C3"} -->

| 1 <!-- xlsx-formula:{"formula":"=SEQUENCE(2,2)","spill":"D4"} --> | 2 |
| --- | --- |
| 3 | 4 |
| #SPILL! <!-- xlsx-formula:{"formula":"=SEQUENCE(1,2)","spill":"C5"} --> | blocked |
"#;
        let verify = |bytes: &[u8]| {
            let workbook = crate::read(bytes).unwrap();
            let sheet = sheet_of_slide(&workbook.slides[0]).unwrap();
            assert_eq!(sheet.spills[&(2, 2)], CellRange {
                first_row: 2, first_column: 2, last_row: 3, last_column: 3,
            });
            assert_eq!(sheet.cell(2, 2).unwrap().formula.as_deref(), Some("SEQUENCE(2,2)"));
            assert_eq!(sheet.cell(3, 3).unwrap().value, CellValue::Number(4.0));
            assert_eq!(sheet.spills[&(4, 2)], CellRange {
                first_row: 4, first_column: 2, last_row: 4, last_column: 2,
            });
            assert_eq!(sheet.cell(4, 2).unwrap().value, CellValue::Error(CellError::Spill));
        };
        let original = import_markdown_to_xlsx_bytes(input.as_bytes()).unwrap();
        verify(&original);
        let markdown = export_workbook_markdown(&crate::read(&original).unwrap()).unwrap();
        assert!(markdown.contains(r#"xlsx-formula:{"formula":"=SEQUENCE(2,2)","spill":"D4"}"#));
        verify(&import_markdown_to_xlsx_bytes(markdown.as_bytes()).unwrap());

        for invalid in [input.replace("D4", "B4"), input.replace("D4", "XFE4"), input.replace("C5", "D5")] {
            assert!(open_markdown_workbook(invalid.into_bytes()).is_err());
        }
    }

    #[test]
    fn ibis_workbook_and_direct_formulas_evaluate_on_open() {
        use ibis_doc_model::{CellValue, sheet_calc::sheet_of_slide};

        let sample = include_str!("../../../../assets/help/samples/workbook-sheet.md");
        assert!(is_workbook_markdown(sample.as_bytes()));

        let opened = open_markdown_workbook(sample.as_bytes().to_vec()).expect("open sample workbook-sheet.md");
        let wb = opened.presentation.workbook.as_deref().expect("workbook metadata");
        assert_eq!(wb.sheets.len(), 2);
        assert_eq!(wb.sheets[0].name, "売上計画");
        assert_eq!(wb.sheets[1].name, "構成メモ");

        let sheet = sheet_of_slide(&opened.presentation.slides[0]).expect("売上計画 sheet");
        assert_eq!(sheet.cell(1, 3).unwrap().formula.as_deref(), Some("B2+C2"));
        assert_eq!(sheet.cell(1, 3).unwrap().value, CellValue::Number(270.0));
        assert_eq!(sheet.cell(2, 3).unwrap().formula.as_deref(), Some("B3+C3"));
        assert_eq!(sheet.cell(2, 3).unwrap().value, CellValue::Number(175.0));
        assert_eq!(sheet.cell(3, 1).unwrap().formula.as_deref(), Some("SUM(B2:B3)"));
        assert_eq!(sheet.cell(3, 1).unwrap().value, CellValue::Number(200.0));
        assert_eq!(sheet.cell(3, 2).unwrap().formula.as_deref(), Some("SUM(C2:C3)"));
        assert_eq!(sheet.cell(3, 2).unwrap().value, CellValue::Number(245.0));
        assert_eq!(sheet.cell(3, 3).unwrap().formula.as_deref(), Some("SUM(D2:D3)"));
        assert_eq!(sheet.cell(3, 3).unwrap().value, CellValue::Number(445.0));
    }

    #[test]
    fn rich_footnotes_and_endnotes_round_trip_blocks() {
        let input = "本文[^1]と補足[^endnote-1]。\n\n[^1]:\n    最初の段落\n\n    次の段落\n\n    - 項目\n\n    | 項目 | 値 |\n    | --- | --- |\n    | 表の本文 | 42 |\n[^endnote-1]:\n    文末注記\n    \n    1. 手順\n";
        let original = import_markdown_to_docx_bytes(input.as_bytes()).unwrap();
        let markdown = export_docx_to_markdown(&original).unwrap();
        assert!(markdown.contains("本文[^1]と補足[^endnote-1]。"));
        assert!(markdown.contains("    | 表の本文 | 42 |"));
        let rebuilt = import_markdown_to_docx_bytes(markdown.as_bytes()).unwrap();
        let doc = crate::read_docx(&rebuilt).unwrap();
        let flow = doc.flow.as_ref().unwrap();
        let note = &flow.footnotes[0];
        assert_eq!(note.id, 1);
        assert!(matches!(&note.blocks[..], [
            Block::Paragraph(first), Block::Paragraph(second), Block::Paragraph(item), Block::Table(_)
        ] if first.text().trim_end().ends_with("最初の段落") && second.text() == "次の段落" && item.list.is_some()),
            "{markdown}");
        assert_eq!(flow.endnotes[0].id, 1);
        assert!(matches!(&flow.endnotes[0].blocks[..], [
            Block::Paragraph(_), Block::Paragraph(item)
        ] if item.list.is_some()));
    }

    #[test]
    fn docx_first_and_even_page_parts_round_trip_with_inheritance() {
        let input = r#"---
even_and_odd_headers: true
---

First section.

::: section {"break":"next-page","title_page":true,"header":"Odd {page}","header_first":"Cover","footer_first":"","header_even":"Even {page}","footer_even":"Total {numpages}"}

Second section.

::: section {"break":"end","title_page":true,"header_first":"","footer_even":"Section {section}"}
"#;
        let first = import_markdown_to_docx_bytes(input.as_bytes()).unwrap();
        let markdown = export_docx_to_markdown(&first).unwrap();
        assert!(markdown.contains("even_and_odd_headers: true"));
        let rebuilt = import_markdown_to_docx_bytes(markdown.as_bytes()).unwrap();
        let opened = crate::read_docx(&rebuilt).unwrap();
        let doc = opened.flow.as_ref().unwrap();
        assert!(doc.even_and_odd && doc.title_page);
        let section = doc.body.iter().find_map(|block| match block {
            Block::Paragraph(p) => p.section.as_deref(),
            _ => None,
        }).unwrap();
        assert!(section.title_page);
        let text = |part: ibis_doc_model::PartKind| {
            serialize_header_footer(section.parts[part.index()].as_deref().unwrap())
        };
        use ibis_doc_model::PartKind::*;
        assert_eq!(text(HeaderFirst), "Cover");
        assert_eq!(text(FooterFirst), "");
        assert_eq!(text(HeaderEven), "Even {page}");
        assert_eq!(text(FooterEven), "Total {numpages}");
        assert!(doc.linked[HeaderEven.index()]);
        assert!(doc.linked[FooterFirst.index()]);
        assert!(!doc.linked[HeaderFirst.index()]);
        assert_eq!(serialize_header_footer(&doc.header_first), "");
        assert_eq!(serialize_header_footer(&doc.footer_even), "Section {section}");
    }

    #[test]
    fn docx_sections_round_trip_page_geometry_break_and_headers() {
        let input = r#"縦向きの本文。

::: section {"break":"next-page","size":[11906,16838],"margins":[1440,1300,1200,1100,720,720,0],"columns":2,"column_gap":300,"column_separator":true,"header":"前半 {page}"}

横向きの本文。

::: section {"break":"end","size":[16838,11906],"columns":1,"first_page":4,"header":"後半","footer":"頁 {page}"}
"#;
        let docx = import_markdown_to_docx_bytes(input.as_bytes()).unwrap();
        let markdown = export_docx_to_markdown(&docx).unwrap();
        let rebuilt = import_markdown_to_docx_bytes(markdown.as_bytes()).unwrap();
        let parsed = crate::read_docx(&rebuilt).unwrap();
        let flow = parsed.flow.as_ref().unwrap();
        let [Block::Paragraph(first), Block::Paragraph(last)] = flow.body.as_slice() else {
            panic!("expected the two original body paragraphs: {markdown}");
        };
        let section = first.section.as_ref().unwrap();
        assert_eq!(first.section_break, ibis_doc_model::SectionBreak::NextPage);
        assert_eq!(section.page.size, EmuSize::new(11906 * 635, 16838 * 635));
        assert_eq!(section.page.right, 1300 * 635);
        assert_eq!(section.page.columns.count, 2);
        assert_eq!(section.page.columns.space, 300 * 635);
        assert!(section.page.columns.separator);
        assert_eq!(serialize_header_footer(section.parts[0].as_deref().unwrap()), "前半 {page}");
        assert_eq!(flow.page.size, EmuSize::new(16838 * 635, 11906 * 635));
        assert!(flow.restart_numbering);
        assert_eq!(flow.page.first_page, 4);
        assert_eq!(last.text(), "横向きの本文。");
        assert_eq!(serialize_header_footer(&flow.header), "後半");
        assert_eq!(serialize_header_footer(&flow.footer), "頁 {page}");
        assert!(import_markdown_to_docx_bytes(input.replace("11906,16838", "0,16838").as_bytes()).is_err());
    }

    #[test]
    fn docx_page_fields_round_trip_in_body_and_footer() {
        let input = r#"---
footer: "{page} / {{field:pages}}"
---
# Target {#target}

Page {{field:page}}, section {{field:section}}, section pages {{field:section-pages}}, target page {{field:page-ref:target}}, formatted {{field:page:ROMAN}}.
"#;
        let docx = import_markdown_to_docx_bytes(input.as_bytes()).unwrap();
        let markdown = export_docx_to_markdown(&docx).unwrap();
        for marker in ["{{field:page}}", "{{field:pages}}", "{{field:section}}", "{{field:section-pages}}", "{{field:page-ref:target}}", "{{field:page:ROMAN}}"] {
            assert!(markdown.contains(marker), "missing {marker}: {markdown}");
        }
        let rebuilt = import_markdown_to_docx_bytes(markdown.as_bytes()).unwrap();
        let package = ibis_ooxml::Package::open(rebuilt).unwrap();
        let body = String::from_utf8(package.read("word/document.xml").unwrap()).unwrap();
        for instruction in [" PAGE ", " SECTION ", " SECTIONPAGES ", r" PAGEREF target \h ", r" PAGE \* ROMAN "] {
            assert!(body.contains(instruction), "missing {instruction}");
        }
        let footer = package.names().find(|part| part.starts_with("word/footer") && part.ends_with(".xml")).unwrap();
        let footer = String::from_utf8(package.read(footer).unwrap()).unwrap();
        assert!(footer.contains(" NUMPAGES "));
        assert_eq!(format_markdown_inline_field(r"NUMPAGES \# 000", "003"), "003");
    }

    #[test]
    fn detects_presentation_markdown_frontmatter() {
        assert!(is_presentation_markdown(b"---\nmarp: true\ntitle: Deck\n---\n\n# Slide 1\n"));
        assert!(is_presentation_markdown(b"---\r\ntype: slides\r\n---\r\n# Intro\n"));
        assert!(!is_presentation_markdown(b"---\ntitle: Notes\n---\n\n# Document\n"));
        assert!(!is_presentation_markdown(b"# Plain document\n\n---\n\nSecond section\n"));
    }

    #[test]
    fn reparse_markdown_document_preserves_view_mode_and_supports_undo() {
        let initial = "# Original\n\nHello world.\n";
        let mut opened = open_markdown(initial.as_bytes().to_vec()).expect("open_markdown");
        {
            let flow = std::sync::Arc::make_mut(opened.presentation.flow.as_mut().unwrap());
            flow.view_mode = ibis_doc_model::DocumentViewMode::Web;
        }
        let current_doc = opened.presentation.flow.as_ref().unwrap().clone();
        let mut media = opened.presentation.media.clone();
        let updated_md = "---\ntitle: Updated\n---\n\n# Revised\n\nUpdated **body**.\n";
        let new_doc = reparse_markdown_document(
            updated_md,
            &current_doc,
            &mut media,
            Some(&opened.source),
            Some(&opened.presentation),
            None,
        )
        .expect("reparse_markdown_document");
        assert_eq!(new_doc.view_mode, ibis_doc_model::DocumentViewMode::Web);

        let inverse = opened
            .presentation
            .apply(ibis_doc_model::Command::Flow(
                ibis_doc_model::FlowCommand::ReplaceDocument(Box::new(new_doc)),
            ))
            .expect("apply ReplaceDocument");
        let exported_after = export_markdown(
            opened.presentation.flow.as_ref().unwrap(),
            &opened.presentation.media,
        );
        assert!(exported_after.contains("# Revised"));
        assert!(exported_after.contains("Updated **body**."));

        opened.presentation.apply(inverse).expect("undo ReplaceDocument");
        let exported_undone = export_markdown(
            opened.presentation.flow.as_ref().unwrap(),
            &opened.presentation.media,
        );
        assert!(exported_undone.contains("# Original"));
        assert!(exported_undone.contains("Hello world."));
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn obsidian_vault_image_embeds_resolve_attachment_folder_and_vault_paths() {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("ibis-md-vault-{}-{nonce}-{id}", std::process::id()));
        let vault = root.join("vault");
        let note_dir = vault.join("notes/sub");
        std::fs::create_dir_all(vault.join(".obsidian")).unwrap();
        std::fs::create_dir_all(vault.join("attachments")).unwrap();
        std::fs::create_dir_all(vault.join("media")).unwrap();
        std::fs::create_dir_all(vault.join("other/deep")).unwrap();
        std::fs::create_dir_all(&note_dir).unwrap();

        // Minimal 1x1 PNG header + bytes.
        const TINY_PNG: &[u8] = &[
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H',
            b'D', b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, b'I', b'D', b'A', b'T', 0x78,
            0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00,
            0x00, 0x00, 0x00, b'I', b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82,
        ];
        std::fs::write(
            vault.join(".obsidian/app.json"),
            r#"{"attachmentFolderPath":"attachments"}"#,
        )
        .unwrap();
        std::fs::write(vault.join("attachments/hero.png"), TINY_PNG).unwrap();
        std::fs::write(vault.join("media/nested.png"), TINY_PNG).unwrap();
        std::fs::write(vault.join("other/deep/found.png"), TINY_PNG).unwrap();
        std::fs::write(root.join("outside.png"), TINY_PNG).unwrap();

        let md = concat!(
            "![[hero.png]]\n\n",
            "![[media/nested.png]]\n\n",
            "![[found.png]]\n\n",
            "![rel](../../attachments/hero.png)\n\n",
            "![escape](../../../outside.png)\n",
        );
        let opened = open_markdown_with_base_dir(md.as_bytes().to_vec(), Some(&note_dir))
            .expect("open_markdown_with_base_dir");
        // 4 images inside the vault should be loaded; the escaped outside.png must be rejected.
        assert_eq!(opened.presentation.media.len(), 4);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn slide_auto_layout_auto_cards_and_columns_arrange_horizontally() {
        let md = br"---
marp: true
theme: modern
header: 'Design System'
footer: 'soraneDocs 2026'
---

# Three Pillars

### 1. Structure First
- Zero manual coordinates
- Headings drive layout

### 2. Native Objects
- Mermaid & PlantUML
- Native OMML equations

### 3. Safe Autofit
- CJK wrap estimation
- PowerPoint normAutofit

---

<!-- _layout: columns -->

# Two Clean Columns

### Before
- Hand-tuned EMU frames
- Frequent text overflow

### After
- Semantic Markdown
- Balanced columns
";
        let pptx = import_markdown_to_pptx_bytes(md).expect("import_markdown_to_pptx_bytes");
        let deck = crate::read(&pptx).expect("read pptx");
        assert_eq!(deck.slides.len(), 2);

        // Slide 1: 3 rounded auto-cards arranged left-to-right, all within slide bounds.
        let s0 = &deck.slides[0];
        let mut cards: Vec<_> = s0
            .shapes
            .iter()
            .filter(|sh| {
                matches!(
                    &sh.kind,
                    ShapeKind::Auto(auto)
                        if matches!(auto.geometry, ibis_doc_model::Geometry::RoundRect { .. })
                            && auto.text.is_some()
                )
            })
            .map(|sh| sh.frame)
            .collect();
        cards.sort_by_key(|f| f.x);
        assert_eq!(cards.len(), 3, "expected 3 rounded cards");
        assert!(cards[0].x + cards[0].width < cards[1].x);
        assert!(cards[1].x + cards[1].width < cards[2].x);
        assert_eq!(cards[0].y, cards[1].y);

        // Header and footer text present
        let all_text: String = s0
            .shapes
            .iter()
            .filter_map(|sh| sh.text_body())
            .map(ibis_doc_model::TextBody::text)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(all_text.contains("Design System"));
        assert!(all_text.contains("soraneDocs 2026"));

        // Slide 2: clean columns (no rounded card borders)
        let s1 = &deck.slides[1];
        let s1_cards = s1
            .shapes
            .iter()
            .filter(|sh| {
                matches!(
                    &sh.kind,
                    ShapeKind::Auto(auto)
                        if matches!(auto.geometry, ibis_doc_model::Geometry::RoundRect { .. })
                )
            })
            .count();
        assert_eq!(s1_cards, 0, "columns layout should omit card chrome");

        for slide in &deck.slides {
            for shape in &slide.shapes {
                let f = shape.frame;
                assert!(f.x >= 0 && f.y >= 0, "negative frame {f:?}");
                assert!(f.x + f.width <= deck.slide_size.width, "width overflow {f:?}");
                assert!(f.y + f.height <= deck.slide_size.height, "height overflow {f:?}");
            }
        }
    }

    #[test]
    fn slide_auto_layout_full_stack_math_callout_code_and_proportional_table() {
        let md = br#"---
marp: true
theme: modern
---

# Full-Stack Elements

Inline equation $E = mc^2$ in body text.

$$
\theta_{t+1} = \theta_t - \eta \nabla_\theta J(\theta_t)
$$

> [!TIP] Native Editable Output
> Callouts become rounded cards with a colored accent bar.

```rust
fn main() {
    println!("soraneDocs");
}
```

---

# Proportional Table

Short lead sentence above a wide table.

| No. | Layout | Trigger | Override | Description of intended presentation scenario |
| :---: | :--- | :--- | :--- | :--- |
| 1 | Cards | 2-4 subheadings | _layout: cards | Side-by-side comparison cards for pillars and steps |
| 2 | Wide | Short lead + table | _layout: visual-top | Full-width diagrams and wide data tables |
"#;
        let pptx = import_markdown_to_pptx_bytes(md).expect("import_markdown_to_pptx_bytes");
        let deck = crate::read(&pptx).expect("read pptx");
        assert_eq!(deck.slides.len(), 2);

        // Slide 1: verify native OMML math survived PPTX round-trip, plus callout & code rounded boxes.
        let s0 = &deck.slides[0];
        let math_runs: usize = s0
            .shapes
            .iter()
            .filter_map(|sh| sh.text_body())
            .flat_map(|b| &b.paragraphs)
            .flat_map(|p| &p.runs)
            .filter(|r| r.style.math.is_some())
            .count();
        assert!(math_runs >= 2, "expected inline and display OMML math runs, got {math_runs}");

        let rounded_boxes = s0
            .shapes
            .iter()
            .filter(|sh| {
                matches!(
                    &sh.kind,
                    ShapeKind::Auto(auto)
                        if matches!(auto.geometry, ibis_doc_model::Geometry::RoundRect { .. })
                )
            })
            .count();
        assert!(rounded_boxes >= 2, "expected callout card and code box, got {rounded_boxes}");

        // Slide 2: wide table placed below lead text, with proportional column widths (short No. < long description).
        let s1 = &deck.slides[1];
        let table_shape = s1
            .shapes
            .iter()
            .find(|sh| matches!(sh.kind, ShapeKind::Table(_)))
            .expect("table shape");
        let ShapeKind::Table(table) = &table_shape.kind else { unreachable!() };
        assert_eq!(table.columns.len(), 5);
        assert!(
            table.columns[0] < table.columns[4],
            "short column should be narrower than description column: {:?}",
            table.columns
        );
        // Wide table should span most of the slide width (> 75%)
        assert!(
            table_shape.frame.width > deck.slide_size.width * 75 / 100,
            "expected wide table layout, got width {}",
            table_shape.frame.width
        );
    }

    #[test]
    fn slide_auto_layout_visual_grid_invert_and_vertical_japanese() {
        let md = r#"---
marp: true
---

# Two Charts Grid

Compare two native charts side by side.

```mermaid
pie
  title Share
  "A" : 60
  "B" : 40
```

```mermaid
xychart-beta
  title "Trend"
  x-axis [Q1, Q2]
  bar [10, 20]
```

---

<!-- _class: invert -->

# Dark Section Divider

Inverted dark background with a single directive.

---

<!-- _layout: vertical -->

# 縦書きスライド

日本語の縦書きスライドをネイティブに生成します。
"#
        .as_bytes();
        let pptx = import_markdown_to_pptx_bytes(md).expect("import_markdown_to_pptx_bytes");
        let deck = crate::read(&pptx).expect("read pptx");
        assert_eq!(deck.slides.len(), 3);

        // Slide 1: 2 charts arranged horizontally side by side
        let mut charts: Vec<_> = deck.slides[0]
            .shapes
            .iter()
            .filter(|sh| matches!(sh.kind, ShapeKind::Chart(_)))
            .map(|sh| sh.frame)
            .collect();
        charts.sort_by_key(|f| f.x);
        assert_eq!(charts.len(), 2);
        assert!(
            charts[0].x + charts[0].width < charts[1].x,
            "expected side-by-side grid for 2 charts: {charts:?}"
        );

        // Slide 2: inverted dark background
        assert!(
            matches!(deck.slides[1].background, Fill::Solid(c) if c.rgb == Rgb(0x0F172A)),
            "expected dark inverted background, got {:?}",
            deck.slides[1].background
        );

        // Slide 3: vertical writing preserved through PPTX round-trip
        let has_vertical = deck.slides[2]
            .shapes
            .iter()
            .filter_map(|sh| sh.text_body())
            .any(|body| body.vertical);
        assert!(has_vertical, "expected vertical TextBody on vertical slide");
    }

    #[test]
    fn slide_auto_layout_kpi_timeline_compare_syntax_animation_and_morph() {
        let md = r#"---
marp: true
theme: modern
---

# Expressive Deck

Subtitle on gradient cover.

---

<!-- _animate: cards -->

# Key Metrics

### 98.4%
Availability across regions

### +42%
Authoring speed increase

### 0 ms
Manual coordinate tuning

---

<!-- _transition: morph 650ms -->

# Before and After

### Before
- Hand-tuned frames

### After
- Semantic auto-layout

---

# Delivery Roadmap

### Step 1: Author
- Write clean Markdown

### Step 2: Layout
- Engine arranges blocks

### Step 3: Export
- Native editable PPTX

---

<!-- _animate: bullets -->

# Highlighted Code & Bullets

- First point
- Second point

```rust
// Native syntax highlight
pub fn build(n: usize) -> String {
    format!("slides: {}", n)
}
```
"#
        .as_bytes();
        let pptx = import_markdown_to_pptx_bytes(md).expect("import_markdown_to_pptx_bytes");
        let deck = crate::read(&pptx).expect("read pptx");
        assert_eq!(deck.slides.len(), 5);

        // Slide 0: gradient cover backdrop
        assert!(
            matches!(deck.slides[0].background, Fill::Linear { .. }),
            "expected gradient cover backdrop, got {:?}",
            deck.slides[0].background
        );

        // Slide 1: KPI cards with oversized metric font (>= 40pt) and card animations
        let kpi_max_hp = deck.slides[1]
            .shapes
            .iter()
            .skip(1)
            .filter_map(|sh| sh.text_body())
            .flat_map(|b| &b.paragraphs)
            .flat_map(|p| &p.runs)
            .filter_map(|r| r.style.font_size)
            .max()
            .unwrap_or(0);
        assert!(kpi_max_hp >= 4000, "expected oversized KPI metric font, got {kpi_max_hp}");
        assert_eq!(deck.slides[1].animations.len(), 3, "expected 3 card animations");

        // Slide 2: Compare layout has center arrow line
        let compare_arrows = deck.slides[2]
            .shapes
            .iter()
            .filter(|sh| matches!(sh.kind, ShapeKind::Line(_)))
            .count();
        assert_eq!(compare_arrows, 1, "expected 1 center compare arrow");

        // Slide 3: Timeline has 3 circular badges + 2 arrow connectors + morph transition & auto morph names
        let ellipses = deck.slides[3]
            .shapes
            .iter()
            .filter(|sh| {
                matches!(
                    &sh.kind,
                    ShapeKind::Auto(a) if matches!(a.geometry, ibis_doc_model::Geometry::Ellipse)
                )
            })
            .count();
        let timeline_arrows = deck.slides[3]
            .shapes
            .iter()
            .filter(|sh| matches!(sh.kind, ShapeKind::Line(_)))
            .count();
        assert_eq!(ellipses, 3, "expected 3 numbered step badges");
        assert_eq!(timeline_arrows, 2, "expected 2 timeline connector arrows");
        assert_eq!(
            deck.slides[3].transition.as_ref().map(|t| t.effect.as_str()),
            Some("morph")
        );
        assert!(
            deck.slides[3].shape_names.values().any(|n| n == "!!ibis-title"),
            "expected auto-assigned !!ibis-title morph name on target slide"
        );
        assert!(
            deck.slides[2].shape_names.values().any(|n| n == "!!ibis-title"),
            "expected auto-assigned !!ibis-title morph name on preceding slide"
        );

        // Slide 4: syntax-highlighted code box uses multiple distinct colors, plus bullet animations
        let code_colors: std::collections::HashSet<Rgb> = deck.slides[4]
            .shapes
            .iter()
            .filter(|sh| {
                matches!(
                    &sh.kind,
                    ShapeKind::Auto(a) if matches!(a.geometry, ibis_doc_model::Geometry::RoundRect { .. })
                )
            })
            .filter_map(|sh| sh.text_body())
            .flat_map(|b| &b.paragraphs)
            .flat_map(|p| &p.runs)
            .filter_map(|r| r.style.color)
            .collect();
        assert!(
            code_colors.len() >= 3,
            "expected multi-color syntax highlighting, got {} colors: {:?}",
            code_colors.len(),
            code_colors
        );
        assert!(
            deck.slides[4].animations.len() >= 2,
            "expected per-bullet animations, got {}",
            deck.slides[4].animations.len()
        );

        // Layout diagnostics smoke check
        let diags = slide_layout::diagnose_slide_layout(&deck.slides[1], 1);
        assert!(diags.is_empty(), "concise KPI slide should have no density warnings: {diags:?}");

        for (idx, slide) in deck.slides.iter().enumerate() {
            for shape in &slide.shapes {
                let f = shape.frame;
                assert!(f.x >= 0 && f.y >= 0, "slide {idx} negative frame {f:?}");
                assert!(f.x + f.width <= deck.slide_size.width, "slide {idx} width overflow {f:?}");
                assert!(f.y + f.height <= deck.slide_size.height, "slide {idx} height overflow {f:?}");
            }
        }
    }

    #[test]
    fn slide_auto_layout_walkthrough_sample_deck_builds_clean_pptx() {
        // The full fixture uses more than the default test stack on Linux debug builds.
        let result = std::thread::Builder::new()
            .stack_size(8 * 1024 * 1024)
            .spawn(check_slide_auto_layout_walkthrough)
            .expect("start walkthrough test thread")
            .join();
        if let Err(panic) = result {
            std::panic::resume_unwind(panic);
        }
    }

    fn check_slide_auto_layout_walkthrough() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../www/samples/slide-auto-layout-walkthrough.md");
        let data = std::fs::read(&path).expect("read walkthrough sample");
        // Verify live in-memory open (used by Web/Split preview) populates math.linear() & Cambria Math
        let live = open_markdown_presentation(data.clone()).expect("open walkthrough live");
        let live_math_runs: Vec<_> = live.presentation.slides[11]
            .shapes
            .iter()
            .filter_map(|s| s.text_body())
            .flat_map(|b| b.paragraphs.iter())
            .flat_map(|p| p.runs.iter())
            .filter(|r| r.style.math.is_some())
            .collect();
        assert!(live_math_runs.len() >= 2, "expected inline and display math runs on slide 12");
        for r in &live_math_runs {
            assert!(
                !r.text.trim().is_empty(),
                "live math run must have non-whitespace linear text for rich_text rendering: {r:?}"
            );
            assert_eq!(
                r.style.font.as_deref(),
                Some("Cambria Math"),
                "live math run must use Cambria Math font: {r:?}"
            );
        }
        let pptx = import_markdown_to_pptx_bytes(&data).expect("convert walkthrough deck to pptx");
        let deck = crate::read(&pptx).expect("read generated walkthrough pptx");
        assert_eq!(deck.slides.len(), 16, "expected 16 walkthrough slides");
        for (idx, slide) in deck.slides.iter().enumerate() {
            for shape in &slide.shapes {
                let f = shape.frame;
                assert!(f.x >= 0 && f.y >= 0, "slide {idx} negative frame {f:?}");
                assert!(
                    f.x + f.width <= deck.slide_size.width,
                    "slide {idx} width overflow {f:?}"
                );
                assert!(
                    f.y + f.height <= deck.slide_size.height,
                    "slide {idx} height overflow {f:?}"
                );
            }
            let diags = slide_layout::diagnose_slide_layout_with_size(slide, idx, deck.slide_size);
            let geom_issues: Vec<_> = diags
                .iter()
                .filter(|d| matches!(d.kind, "out_of_bounds" | "shape_overlap" | "text_overflow"))
                .collect();
            assert!(
                geom_issues.is_empty(),
                "walkthrough slide {} has geometric layout issues: {:?}",
                idx + 1,
                geom_issues
            );
        }
    }

    #[test]
    fn slide_auto_layout_design_systems_bg_images_and_ai_diagnostics() {
        // 1. Built-in Digital Agency Design System via `design_system: dads` (no disk folder required)
        let dads_md = r#"---
marp: true
design_system: dads
---

# 行政デジタル化計画

デジタル庁デザインシステム準拠

---

# 構成図

```mermaid
flowchart LR
  A[申請] --> B[審査] --> C[交付]
```
"#
        .as_bytes();
        let opened = open_markdown_presentation(dads_md.to_vec()).expect("open dads deck");
        assert!(
            opened
                .presentation
                .theme_colors
                .iter()
                .any(|(k, rgb)| k == "accent1" && *rgb == Rgb(0x0017C1)),
            "expected DADS accent1 #0017C1 in theme_colors: {:?}",
            opened.presentation.theme_colors
        );

        // 2. Dark theme (`nord`) places a light backing card behind Mermaid SVG diagrams
        let nord_md = r#"---
marp: true
theme: nord
---

# Dark Diagram

```mermaid
flowchart LR
  Client --> Server
```
"#
        .as_bytes();
        let nord_pptx = import_markdown_to_pptx_bytes(nord_md).expect("nord pptx");
        let nord_deck = crate::read(&nord_pptx).expect("read nord pptx");
        let has_light_svg_card = nord_deck.slides[0].shapes.iter().any(|sh| {
            matches!(
                &sh.kind,
                ShapeKind::Auto(auto)
                    if matches!(auto.geometry, ibis_doc_model::Geometry::RoundRect { .. })
                        && matches!(&auto.fill, Fill::Solid(c) if c.rgb == Rgb(0xF8FAFC))
            )
        });
        assert!(has_light_svg_card, "expected light backing card behind SVG on dark nord slide");

        // 3. Full background image (`![bg]`) with scrim and split background (`![bg left:40%]`)
        const TINY_PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
        let bg_md = format!(
            "---\nmarp: true\n---\n\n# Hero Cover\n\nSubtitle\n\n![bg](data:image/png;base64,{TINY_PNG_B64})\n\n---\n\n# Split Slide\n\n- Point A\n- Point B\n\n![bg left:40%](data:image/png;base64,{TINY_PNG_B64})\n"
        );
        let bg_pptx = import_markdown_to_pptx_bytes(bg_md.as_bytes()).expect("bg pptx");
        let bg_deck = crate::read(&bg_pptx).expect("read bg pptx");
        assert_eq!(bg_deck.slides.len(), 2);
        assert!(matches!(bg_deck.slides[0].shapes[0].kind, ShapeKind::Picture(_)));
        assert_eq!(bg_deck.slides[0].shapes[0].frame.width, bg_deck.slide_size.width);
        assert!(matches!(bg_deck.slides[0].shapes[1].kind, ShapeKind::Auto(_)));
        let split_pic = bg_deck.slides[1]
            .shapes
            .iter()
            .find(|sh| matches!(sh.kind, ShapeKind::Picture(_)))
            .expect("split picture");
        assert_eq!(split_pic.frame.x, 0);
        assert_eq!(split_pic.frame.width, bg_deck.slide_size.width * 40 / 100);
        assert!(
            bg_deck.slides[1].shapes[0].frame.x >= split_pic.frame.width,
            "title should be placed to the right of split-left image"
        );

        // 4. `export_ai_source` returns structured presentation JSON with layout diagnostics
        let dense_body = "非常に長い本文テキストがここに続きます。".repeat(25);
        let dense_md = format!("---\nmarp: true\ntheme: gov-uk\n---\n\n# Dense Slide\n\n{dense_body}\n");
        let ai_json = export_ai_source(dense_md.as_bytes()).expect("export_ai_source presentation");
        assert_eq!(ai_json["kind"], "presentation");
        assert_eq!(ai_json["slideCount"], 1);
        let diags = ai_json["diagnostics"].as_array().expect("diagnostics array");
        assert!(
            diags.iter().any(|d| d["code"] == "high_text_density"),
            "expected high_text_density diagnostic in ai-json: {diags:?}"
        );
    }

    #[test]
    fn slide_auto_layout_table_to_chart_status_badges_word_ds_and_geom_diagnostics() {
        // 1. Table-to-native-chart (`<!-- _chart: column "四半期売上" -->`),
        //    numeric right-alignment, status badges, theme_fonts, and cover chrome suppression.
        let md = r#"---
marp: true
theme: dads
paginate: true
footer: "soraneDocs"
---

# 表紙タイトル

デジタル庁デザインシステム準拠

---

<!-- _chart: column "四半期売上" -->

# 売上推移（表→ネイティブグラフ）

| 四半期 | 2025 | 2026 |
| --- | --- | --- |
| Q1 | 120 | 165 |
| Q2 | 145 | 210 |
| Q3 | 160 | 240 |

---

# 進捗サマリー（数値右寄せ＋ステータス自動配色）

| タスク | 件数 | 進捗率 | 状態 |
| --- | --- | --- | --- |
| API設計 | 12 | 100% | 完了 |
| 移行検証 | 8 | 65% | 進行中 |
| 性能試験 | 4 | 15% | リスク |
"#;
        let opened = open_markdown_presentation(md.as_bytes().to_vec()).expect("open deck");
        let fonts = opened.presentation.theme_fonts.as_ref().expect("dads theme_fonts");
        assert_eq!(fonts.major.east_asian.as_deref(), Some("Noto Sans JP"));
        // Cover slide suppresses deck-wide footer & page number
        let cover_has_footer = opened.presentation.slides[0]
            .shapes
            .iter()
            .filter_map(|s| s.text_body())
            .any(|b| b.text().contains("soraneDocs"));
        assert!(!cover_has_footer, "cover slide should suppress deck footer");

        let pptx = import_markdown_to_pptx_bytes(md.as_bytes()).expect("convert to pptx");
        let deck = crate::read(&pptx).expect("read pptx");
        assert_eq!(deck.slides.len(), 3);
        // Slide 2 has a native editable chart converted from the Markdown table
        let chart = deck.slides[1]
            .shapes
            .iter()
            .find_map(|s| match &s.kind {
                ShapeKind::Chart(c) => Some(c.as_ref()),
                _ => None,
            })
            .expect("expected native chart from _chart table");
        assert_eq!(chart.title.as_ref().map(|t| t.text.as_str()), Some("四半期売上"));
        assert_eq!(chart.groups[0].series.len(), 2);

        // Slide 3 table has right-aligned numeric columns & status badge fills
        let tbl = deck.slides[2]
            .shapes
            .iter()
            .find_map(|s| match &s.kind {
                ShapeKind::Table(t) => Some(t),
                _ => None,
            })
            .expect("expected table on slide 3");
        assert_eq!(
            tbl.rows[1].cells[1].text.paragraphs[0].align,
            Some(ibis_doc_model::TextAlign::Right),
            "numeric column should be right-aligned"
        );
        assert!(
            matches!(tbl.rows[1].cells[3].fill, Fill::Solid(c) if c.rgb == Rgb(0xDCFCE7)),
            "完了 cell should get green badge fill"
        );
        assert!(
            matches!(tbl.rows[2].cells[3].fill, Fill::Solid(c) if c.rgb == Rgb(0xFEF3C7)),
            "進行中 cell should get amber badge fill"
        );
        assert!(
            matches!(tbl.rows[3].cells[3].fill, Fill::Solid(c) if c.rgb == Rgb(0xFEE2E2)),
            "リスク cell should get red badge fill"
        );

        // 2. Built-in `design_system: dads` also works in Word (`.docx`) without a disk folder
        let word_md = b"---\ndesign_system: dads\n---\n\n# \xe6\x8f\x90\xe6\xa1\x88\xe6\x9b\xb8\n\n\xe6\x9c\xac\xe6\x96\x87\xe3\x81\xa7\xe3\x81\x99\xe3\x80\x82\n";
        let opened_word = open_markdown(word_md.to_vec()).expect("open word with builtin dads");
        assert!(
            opened_word
                .presentation
                .theme_colors
                .iter()
                .any(|(k, rgb)| k == "accent1" && *rgb == Rgb(0x0017C1)),
            "expected DADS accent1 in Word theme_colors"
        );

        // 3. Geometric diagnostics detect out_of_bounds and shape_overlap on broken slides
        use ibis_doc_model::{Paragraph, Run, RunStyle, TextBody};
        let mut broken = deck.slides[2].clone();
        broken.shapes.push(Shape::new(
            ShapeId(9991),
            EmuRect::new(11_500_000, 1_000_000, 2_000_000, 1_000_000),
            ShapeKind::TextBox(TextBody {
                paragraphs: vec![Paragraph {
                    runs: vec![Run { text: "Out of bounds".to_string(), style: RunStyle::default() }],
                    ..Paragraph::default()
                }],
                ..TextBody::default()
            }),
        ));
        broken.shapes.push(Shape::new(
            ShapeId(9992),
            EmuRect::new(1_000_000, 2_000_000, 3_000_000, 2_000_000),
            ShapeKind::TextBox(TextBody {
                paragraphs: vec![Paragraph {
                    runs: vec![Run { text: "Overlaps table".to_string(), style: RunStyle::default() }],
                    ..Paragraph::default()
                }],
                ..TextBody::default()
            }),
        ));
        let broken_diags = slide_layout::diagnose_slide_layout_with_size(&broken, 0, deck.slide_size);
        assert!(
            broken_diags.iter().any(|d| d.kind == "out_of_bounds"),
            "expected out_of_bounds diagnostic: {broken_diags:?}"
        );
        assert!(
            broken_diags.iter().any(|d| d.kind == "shape_overlap"),
            "expected shape_overlap diagnostic: {broken_diags:?}"
        );
    }

    #[test]
    fn slide_auto_layout_svg_qr_diff_csv_matrix_layers_and_checklist() {
        let md = r##"---
marp: true
theme: dads
---

# Inline SVG & QR Code

```svg
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 320 120" width="320" height="120">
  <rect width="320" height="120" rx="16" fill="#0017C1"/>
  <text x="160" y="68" text-anchor="middle" fill="#FFFFFF" font-size="24">Custom SVG</text>
</svg>
```

```qr
https://docs.sorane.dev
soraneDocs
```

---

# Unified Diff Highlighting

```diff
@@ -1,3 +1,3 @@
 fn render() {
-    let legacy = true;
+    let auto_layout = true;
 }
```

---

<!-- _chart: bar "地域別導入数" -->

# CSV to Native Chart

```csv
地域,導入数
関東,420
関西,280
九州,190
```

---

# SWOT 分析（2×2 マトリクス自動検出）

### 強み (S)
- ネイティブ編集可能 PPTX

### 弱み (W)
- 認知拡大が途上

### 機会 (O)
- AI 生成資料の需要急増

### 脅威 (T)
- 既存スライドツールの慣性

---

<!-- _layout: layers -->

# 3層アーキテクチャ

### プレゼンテーション層
- Markdown / Marp / Split プレビュー

### 自動レイアウト層
- KPI / Matrix / Layers / 幾何診断

### OOXML 生成層
- ネイティブ図形・表・グラフ・数式

---

# リリースチェックリスト

- [x] SVG・QRコード埋め込み
- [x] Diff ハイライト・CSV 変換
- [ ] Graphviz / D2 レンダラ
"##;
        let pptx = import_markdown_to_pptx_bytes(md.as_bytes()).expect("convert rich visuals deck");
        let deck = crate::read(&pptx).expect("read rich visuals pptx");
        assert_eq!(deck.slides.len(), 6);

        // Slide 1: 2 SVG pictures (inline SVG + QR code)
        let s1_pics = deck.slides[0]
            .shapes
            .iter()
            .filter(|s| matches!(s.kind, ShapeKind::Picture(_)))
            .count();
        assert_eq!(s1_pics, 2, "expected inline SVG and QR SVG pictures on slide 1");

        // Slide 2: Diff code box with green (+) and red (-) runs
        let diff_runs: Vec<_> = deck.slides[1]
            .shapes
            .iter()
            .filter_map(|s| s.text_body())
            .flat_map(|b| b.paragraphs.iter())
            .flat_map(|p| p.runs.iter())
            .collect();
        assert!(
            diff_runs.iter().any(|r| r.text.starts_with('+') && r.style.color == Some(Rgb(0x15803D))),
            "expected green diff addition run, shapes: {:?}",
            deck.slides[1].shapes
        );
        assert!(
            diff_runs.iter().any(|r| r.text.starts_with('-') && r.style.color == Some(Rgb(0xB91C1C))),
            "expected red diff deletion run"
        );

        // Slide 3: CSV converted into a native editable bar chart via `_chart: bar`
        let csv_chart = deck.slides[2]
            .shapes
            .iter()
            .find_map(|s| match &s.kind {
                ShapeKind::Chart(c) => Some(c.as_ref()),
                _ => None,
            })
            .expect("expected native chart from ```csv + _chart: bar");
        assert_eq!(csv_chart.title.as_ref().map(|t| t.text.as_str()), Some("地域別導入数"));

        // Slide 4: SWOT auto-detected as 2x2 matrix (2 distinct rows, 2 distinct columns)
        let s4_cards: Vec<_> = deck.slides[3]
            .shapes
            .iter()
            .skip(1)
            .filter(|s| matches!(&s.kind, ShapeKind::Auto(a) if a.text.is_some()))
            .collect();
        assert_eq!(s4_cards.len(), 4, "expected 4 SWOT quadrant cards");
        assert!(s4_cards[0].frame.y == s4_cards[1].frame.y && s4_cards[2].frame.y > s4_cards[0].frame.y);
        assert!(s4_cards[1].frame.x > s4_cards[0].frame.x);

        // Slide 5: 3 horizontal layers (3 label pills + 3 body cards = 6 AutoShapes with text)
        let s5_bands: Vec<_> = deck.slides[4]
            .shapes
            .iter()
            .skip(1)
            .filter(|s| matches!(&s.kind, ShapeKind::Auto(a) if a.text.is_some()))
            .collect();
        assert_eq!(s5_bands.len(), 6, "expected 3 layer label pills + 3 layer body cards");

        // Slide 6: Checklist with green ☑ and muted ☐ runs
        let s6_runs: Vec<_> = deck.slides[5]
            .shapes
            .iter()
            .filter_map(|s| s.text_body())
            .flat_map(|b| b.paragraphs.iter())
            .flat_map(|p| p.runs.iter())
            .collect();
        assert!(s6_runs.iter().any(|r| r.text.contains('☑') && r.style.color == Some(Rgb(0x16A34A))));
        assert!(s6_runs.iter().any(|r| r.text.contains('☐')));

        // All 6 slides pass geometric layout diagnostics cleanly
        for (idx, slide) in deck.slides.iter().enumerate() {
            let diags = slide_layout::diagnose_slide_layout_with_size(slide, idx, deck.slide_size);
            let geom: Vec<_> = diags
                .iter()
                .filter(|d| matches!(d.kind, "out_of_bounds" | "shape_overlap" | "text_overflow"))
                .collect();
            assert!(geom.is_empty(), "slide {} had geometric issues: {:?}", idx + 1, geom);
        }
    }

    #[test]
    fn slide_auto_layout_graphviz_dot_and_d2_diagrams() {
        let md = r#"---
marp: true
theme: carbon
---

# Graphviz DOT 依存関係図

```dot
digraph deps {
  rankdir=LR;
  cli [label="CLI", shape=rounded];
  core [label="Layout Engine", shape=box];
  pptx [label="PPTX Writer", shape=cylinder];
  cli -> core [label="Markdown"];
  core -> pptx [label="Shapes"];
}
```

---

# D2 クラウド構成図

```d2
direction: right
user: "利用者"
cloud: "Cloudflare + WASM" {
  ui: "soraneDocs UI"
  engine: "ibisOffice Engine"
  ui -> engine: "WASM"
}
user -> cloud.ui: "HTTPS"
```
"#;
        let pptx = import_markdown_to_pptx_bytes(md.as_bytes()).expect("convert dot & d2 deck");
        let deck = crate::read(&pptx).expect("read dot & d2 pptx");
        assert_eq!(deck.slides.len(), 2);
        for (idx, slide) in deck.slides.iter().enumerate() {
            let has_svg_pic = slide.shapes.iter().any(|s| matches!(s.kind, ShapeKind::Picture(_)));
            assert!(has_svg_pic, "expected rendered diagram SVG picture on slide {}", idx + 1);
            let diags = slide_layout::diagnose_slide_layout_with_size(slide, idx, deck.slide_size);
            let geom: Vec<_> = diags
                .iter()
                .filter(|d| matches!(d.kind, "out_of_bounds" | "shape_overlap" | "text_overflow"))
                .collect();
            assert!(geom.is_empty(), "slide {} had geometric issues: {:?}", idx + 1, geom);
        }
    }

    #[test]
    fn slide_auto_layout_chat_progress_link_browser_funnel_and_pullquote() {
        let md = r#"---
marp: true
theme: dads
---

# 対話デモ（チャット吹き出し）

```chat
< ユーザー: Markdownだけでプレゼンが作れますか？
> AI: はい。見出しとテキストを書くだけで自動配置します。
< ユーザー: PowerPointで編集できますか？
> AI: すべてネイティブ図形なのでそのまま編集できます。
```

---

# プロジェクト進捗ゲージ

```progress
自動レイアウト基盤: 100%
デザインシステム対応: 95%
MCP 自己検証ループ: 60%
上流 Issue 提案: 20%
```

---

# Web リンクカード & ブラウザモック

```link
url: https://docs.sorane.dev
title: soraneDocs
description: Markdown からネイティブ編集可能 PPTX を生成
```

```browser
https://docs.sorane.dev
# soraneDocs Live Split
- Markdown 編集と即時プレビュー
- ワンクリックでテーマ切替
```

---

<!-- _layout: funnel -->

# 導入ファネル

### 認知（10,000）
- 記事・SNS・OSS 公開

### 試用（3,200）
- ブラウザでサンプルを即時体験

### 導入（850）
- チーム資料作成へ定着

---

# プルクォート（出典自動右寄せ）

> デザインは見た目だけではない。どう機能するかだ。
> — スティーブ・ジョブズ
"#;
        let pptx = import_markdown_to_pptx_bytes(md.as_bytes()).expect("convert idioms deck");
        let deck = crate::read(&pptx).expect("read idioms pptx");
        assert_eq!(deck.slides.len(), 5);

        // Slide 1: 4 chat turns => 4 Ellipse avatars + 4 RoundRect speech bubbles
        let ellipses = deck.slides[0]
            .shapes
            .iter()
            .filter(|s| matches!(&s.kind, ShapeKind::Auto(a) if matches!(a.geometry, ibis_doc_model::Geometry::Ellipse)))
            .count();
        assert_eq!(ellipses, 4, "expected 4 circular speaker avatars");

        // Slide 2: 4 progress items => percentage labels including 100% and 20%
        let s2_text: String = deck.slides[1]
            .shapes
            .iter()
            .filter_map(|s| s.text_body())
            .map(|b| b.text())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(s2_text.contains("100%") && s2_text.contains("20%"));

        // Slide 3: Link card SVG + Browser mock SVG
        let s3_pics = deck.slides[2]
            .shapes
            .iter()
            .filter(|s| matches!(s.kind, ShapeKind::Picture(_)))
            .count();
        assert_eq!(s3_pics, 2, "expected link card and browser mock SVGs");

        // Slide 4: Funnel bands narrow progressively from top to bottom
        let funnel_bands: Vec<_> = deck.slides[3]
            .shapes
            .iter()
            .skip(1)
            .filter(|s| matches!(&s.kind, ShapeKind::Auto(a) if a.text.is_some()))
            .collect();
        assert_eq!(funnel_bands.len(), 3);
        assert!(funnel_bands[0].frame.width > funnel_bands[1].frame.width);
        assert!(funnel_bands[1].frame.width > funnel_bands[2].frame.width);

        // Slide 5: Pull-quote attribution right-aligned
        let quote_box = deck.slides[4]
            .shapes
            .iter()
            .skip(1)
            .find_map(|s| s.text_body())
            .expect("quote text body");
        assert_eq!(
            quote_box.paragraphs.last().and_then(|p| p.align),
            Some(ibis_doc_model::TextAlign::Right),
            "pull-quote attribution should be right-aligned"
        );

        // Zero geometric issues across all 5 slides
        for (idx, slide) in deck.slides.iter().enumerate() {
            let diags = slide_layout::diagnose_slide_layout_with_size(slide, idx, deck.slide_size);
            let geom: Vec<_> = diags
                .iter()
                .filter(|d| matches!(d.kind, "out_of_bounds" | "shape_overlap" | "text_overflow"))
                .collect();
            assert!(geom.is_empty(), "slide {} had geometric issues: {:?}", idx + 1, geom);
        }
    }

    #[test]
    fn slide_auto_layout_tech_architecture_deck() {
        let md = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../www/samples/tech-architecture-showcase.md"),
        )
        .expect("read tech-architecture-showcase.md");
        let pptx = import_markdown_to_pptx_bytes(md.as_bytes()).expect("convert tech arch deck");
        let deck = crate::read(&pptx).expect("read tech arch pptx");
        assert_eq!(deck.slides.len(), 8);

        let slide_text = |idx: usize| -> String {
            deck.slides[idx]
                .shapes
                .iter()
                .filter_map(|s| s.text_body())
                .map(|b| b.text())
                .collect::<Vec<_>>()
                .join(" ")
        };

        // Slide 1: :::notes extracted into native Slide.notes and stripped from body
        assert!(
            deck.slides[0].notes.contains("notesSlide XML"),
            "expected :::notes in slide 1 notes, got {:?}",
            deck.slides[0].notes
        );
        assert!(!slide_text(0).contains(":::notes"));

        // Slide 2: YAML arch diagram with CSP badges & native arrow connectors
        let s2 = slide_text(1);
        assert!(s2.contains("[CF]") && s2.contains("[AWS]") && s2.contains("[K8S]") && s2.contains("[GCP]"), "s2={s2}");
        assert!(
            deck.slides[1].shapes.iter().any(|s| matches!(s.kind, ShapeKind::Line(_))),
            "expected native arrow connector lines in arch diagram"
        );
        assert!(deck.slides[1].notes.contains("cf:workers"));

        // Slide 3: ADR decision card with ACCEPTED badge and chosen option
        let s3 = slide_text(2);
        assert!(s3.contains("ACCEPTED") && s3.contains("ADR-012") && s3.contains("✓ CHOSEN"), "s3={s3}");

        // Slide 4: Enhanced code block with title header and line highlight markers
        let s4 = slide_text(3);
        assert!(s4.contains("tech_slides.rs") && s4.contains("[RUST]") && s4.contains('▸'), "s4={s4}");

        // Slide 5: Terminal window with 3 traffic-light dots & title
        let s5 = slide_text(4);
        assert!(s5.contains("zsh — sorane-dev/docs") && s5.contains("cargo test"), "s5={s5}");
        let dots = deck.slides[4]
            .shapes
            .iter()
            .filter(|s| matches!(&s.kind, ShapeKind::Auto(a) if matches!(a.geometry, ibis_doc_model::Geometry::Ellipse)))
            .count();
        assert_eq!(dots, 3, "expected 3 terminal chrome dots");

        // Slide 6: Benchmark comparison with auto-computed 23.3x faster badge + notes
        let s6 = slide_text(5);
        assert!(s6.contains("23.3x faster") && s6.contains("420 ms") && s6.contains("18 ms"), "s6={s6}");
        assert!(deck.slides[5].notes.contains("23.3x"));

        // Slide 7: Bitfield diagram with ruler and multi-row fields
        let s7 = slide_text(6);
        assert!(s7.contains("bit 0") && s7.contains("Version") && s7.contains("Payload Length") && s7.contains("Sequence ID"), "s7={s7}");

        // Slide 8: API endpoint contract with POST badge, path, status, and Request/Response panels
        let s8 = slide_text(7);
        assert!(s8.contains("POST") && s8.contains("/v1/slides/diagnose") && s8.contains("200 OK") && s8.contains("Request") && s8.contains("Response"), "s8={s8}");

        // Zero geometric layout issues across all 8 slides
        for (idx, slide) in deck.slides.iter().enumerate() {
            let diags = slide_layout::diagnose_slide_layout_with_size(slide, idx, deck.slide_size);
            let geom: Vec<_> = diags
                .iter()
                .filter(|d| matches!(d.kind, "out_of_bounds" | "shape_overlap" | "text_overflow"))
                .collect();
            assert!(geom.is_empty(), "slide {} had geometric issues: {:?}", idx + 1, geom);
        }
    }

    #[test]
    fn slide_auto_layout_arch_resolves_external_csp_svg_icon_packs() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let aws_dir = tmp.path().join(".sorane").join("icons").join("aws");
        std::fs::create_dir_all(&aws_dir).expect("create aws icon dir");
        std::fs::write(
            aws_dir.join("lambda.svg"),
            br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><rect width="64" height="64" rx="8" fill="#FF9900"/></svg>"##,
        )
        .expect("write lambda.svg");

        let md = "\
---
marp: true
theme: carbon
---

# CSP Icon Pack Resolution

```arch
zones:
  - id: compute
    label: Cloud Compute
    nodes:
      - { id: fn, label: Render Function, sub: AWS Lambda, icon: aws:lambda }
      - { id: bq, label: Analytics DW, sub: BigQuery, icon: gcp:bigquery }
```
";
        let opened = open_markdown_presentation_with_design_system_dirs(
            md.as_bytes().to_vec(),
            Some(tmp.path()),
            None,
        )
        .expect("open deck with icon pack");
        let slide = &opened.presentation.slides[0];
        let svg_pics = slide
            .shapes
            .iter()
            .filter(|s| matches!(s.kind, ShapeKind::Picture(_)))
            .count();
        assert_eq!(svg_pics, 1, "expected aws:lambda SVG to be embedded as a Picture");

        let text: String = slide
            .shapes
            .iter()
            .filter_map(|s| s.text_body())
            .map(|b| b.text())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(text.contains("Render Function"), "text={text}");
        assert!(text.contains("[GCP]") && text.contains("Analytics DW"), "unmounted icon should fall back to [GCP]: {text}");

        let diags = slide_layout::diagnose_slide_layout_with_size(slide, 0, opened.presentation.slide_size);
        let geom: Vec<_> = diags
            .iter()
            .filter(|d| matches!(d.kind, "out_of_bounds" | "shape_overlap" | "text_overflow"))
            .collect();
        assert!(geom.is_empty(), "CSP icon pack slide had geometric issues: {geom:?}");
    }

    #[test]
    fn slide_auto_layout_arch_tb_dashed_bidirectional_and_same_zone_edges() {
        let md = "\
---
marp: true
theme: carbon
---

# Top-to-Bottom Event Architecture

```arch
direction: tb
zones:
  - id: ingress
    label: Ingress Layer
    color: orange
    nodes:
      - { id: web, label: Web Client, icon: browser }
      - { id: edge, label: Edge Worker, icon: cf:workers }
  - id: core
    label: Event Core
    color: blue
    nodes:
      - { id: api, label: Core API, icon: aws:lambda }
      - { id: mq, label: Event Bus, icon: queue }
edges:
  - web <-> edge: Same-zone sync
  - edge <-> api: HTTPS
  - edge --> mq: Async Event
```
";
        let pptx = import_markdown_to_pptx_bytes(md.as_bytes()).expect("convert tb arch");
        let deck = crate::read(&pptx).expect("read tb arch pptx");
        assert_eq!(deck.slides.len(), 1);
        let slide = &deck.slides[0];

        let lines: Vec<_> = slide
            .shapes
            .iter()
            .filter_map(|s| match &s.kind {
                ShapeKind::Line(stroke) => Some((s.frame, stroke)),
                _ => None,
            })
            .collect();
        assert_eq!(lines.len(), 3, "expected 1 same-zone + 2 inter-zone arrows");
        assert!(
            lines.iter().any(|(_, st)| st.dashed),
            "expected dashed async edge for `-->`"
        );
        assert!(
            lines.iter().any(|(_, st)| !matches!(st.head, ibis_doc_model::LineEnd::None)),
            "expected bidirectional head arrowhead for `<->`"
        );

        let diags = slide_layout::diagnose_slide_layout_with_size(slide, 0, deck.slide_size);
        let geom: Vec<_> = diags
            .iter()
            .filter(|d| matches!(d.kind, "out_of_bounds" | "shape_overlap" | "text_overflow"))
            .collect();
        assert!(geom.is_empty(), "TB arch slide had geometric issues: {geom:?}");
    }

    #[test]
    fn slide_auto_layout_vars_agenda_tree_and_incident() {
        let md = r#"---
marp: true
theme: carbon
footer: "{{vars.project}} {{vars.version}} — Engineering Review"
vars:
  project: soraneDocs
  version: "v0.9"
  latency: "18 ms"
---

# {{vars.project}} {{vars.version}} Release Review

Cold-start PPTX generation in {{latency}} (unknown {{keep.me}} stays literal).

---

# Agenda

<!-- _agenda: 2 -->

---

# Workspace Layout

```tree title="crates/ workspace"
crates/
  ├── ibis-formats/      # Pure-Rust OOXML, Markdown, Mermaid, PlantUML
  │   └── src/markdown/  # Auto-layout engine & tech slide renderers
  ├── ibis-doc-model/    # Core IR (Presentation, Slide, Shape, Table)
  └── sorane-pki/        # X.509, CMS, OpenPGP, age-v1 envelopes
```

---

# Incident Postmortem

```incident
id: INC-2026-042
title: Edge Worker Cache Stampede on PDF Burst
severity: SEV-2
metrics:
  - { label: MTTD, value: "4 min" }
  - { label: MTTR, value: "23 min" }
  - { label: Impact, value: "1.8% req" }
timeline:
  - { time: "14:02 UTC", tag: DETECT, text: P99 latency alert fired (>3s) on ap-northeast edge }
  - { time: "14:09 UTC", tag: MITIGATE, text: Enabled stale-while-revalidate and request coalescing }
  - { time: "14:25 UTC", tag: RESOLVE, text: Error rate returned to 0.00%; cache hit ratio 98.4% }
action: Add singleflight cache lock and automated burst load test in CI.
```
"#;
        let pptx = import_markdown_to_pptx_bytes(md.as_bytes()).expect("convert vars/agenda/tree/incident deck");
        let deck = crate::read(&pptx).expect("read pptx");
        assert_eq!(deck.slides.len(), 4);

        let slide_text = |idx: usize| -> String {
            deck.slides[idx]
                .shapes
                .iter()
                .filter_map(|s| s.text_body())
                .map(|b| b.text())
                .collect::<Vec<_>>()
                .join(" ")
        };

        // Slide 1: YAML vars expanded, unknown placeholder preserved
        let s1 = slide_text(0);
        assert!(s1.contains("soraneDocs v0.9") && s1.contains("18 ms") && s1.contains("{{keep.me}}"), "s1={s1}");

        // Slide 2: Auto-generated agenda with numbered pills & active highlight on #2
        let s2 = slide_text(1);
        assert!(
            s2.contains("01")
                && s2.contains("02")
                && s2.contains("Workspace Layout")
                && s2.contains("▶ Incident Postmortem")
                && s2.contains("soraneDocs v0.9"),
            "s2={s2}"
        );

        // Slide 3: Repository tree with header & right-aligned comments
        let s3 = slide_text(2);
        assert!(
            s3.contains("crates/ workspace")
                && s3.contains("[TREE]")
                && s3.contains("ibis-formats/")
                && s3.contains("# Pure-Rust OOXML"),
            "s3={s3}"
        );

        // Slide 4: Incident postmortem with SEV-2, MTTD/MTTR, timeline tags, preventive action
        let s4 = slide_text(3);
        assert!(
            s4.contains("SEV-2")
                && s4.contains("INC-2026-042")
                && s4.contains("MTTD")
                && s4.contains("23 min")
                && s4.contains("[DETECT]")
                && s4.contains("[RESOLVE]")
                && s4.contains("Preventive Action:"),
            "s4={s4}"
        );

        // Zero geometric layout issues across all 4 slides
        for (idx, slide) in deck.slides.iter().enumerate() {
            let diags = slide_layout::diagnose_slide_layout_with_size(slide, idx, deck.slide_size);
            let geom: Vec<_> = diags
                .iter()
                .filter(|d| matches!(d.kind, "out_of_bounds" | "shape_overlap" | "text_overflow"))
                .collect();
            assert!(geom.is_empty(), "slide {} had geometric issues: {:?}", idx + 1, geom);
        }
    }

    #[test]
    fn slide_auto_layout_surgical_patch_and_auto_split_remediation() {
        let dense_deck = "\
---
marp: true
theme: carbon
---

# Cover Title

Short subtitle.

---

# Overcrowded Architecture Checklist

- Bullet 1: Enforce mutual TLS rotation across regions.
- Bullet 2: Apply strict CSP headers on WASM hosts.
- Bullet 3: Keep deterministic pure-Rust rendering offline.
- Bullet 4: Run geometric layout diagnostics in CI.
- Bullet 5: Store arch diagrams and ADRs in Git.
- Bullet 6: Move detailed talking points to :::notes.
- Bullet 7: Benchmark cold-start WASM latency per PR.
- Bullet 8: Load CSP SVG icon packs outside the repo.
- Bullet 9: Keep every PPTX shape natively editable.
- Bullet 10: Patch single slides surgically via MCP.

:::notes
Keep this note on the first half after auto-splitting.
:::
";
        let opened_before = open_markdown_presentation_with_base_dir(dense_deck.as_bytes().to_vec(), None)
            .expect("open dense deck");
        let report_before = diagnose_presentation_layout(&opened_before.presentation, Some(1));
        assert!(
            !report_before["suggestions"].as_array().unwrap().is_empty(),
            "expected actionable remediation suggestion on dense slide: {report_before}"
        );

        // Auto-split slide 2 into (1/2) and (2/2)
        let (split_md, affected) =
            patch_markdown_slide(dense_deck, 2, SlidePatchAction::AutoSplit).expect("auto_split");
        assert_eq!(affected, vec![2, 3]);
        assert!(split_md.contains("# Overcrowded Architecture Checklist (1/2)"));
        assert!(split_md.contains("# Overcrowded Architecture Checklist (2/2)"));
        assert!(split_md.contains("Keep this note on the first half"));

        let opened_after = open_markdown_presentation_with_base_dir(split_md.as_bytes().to_vec(), None)
            .expect("open split deck");
        assert_eq!(opened_after.presentation.slides.len(), 3);
        let report_after = diagnose_presentation_layout(&opened_after.presentation, None);
        assert_eq!(report_after["issueCount"], 0, "split deck should be clean: {report_after}");
        assert_eq!(report_after["healthy"], true);

        // Surgical Replace, InsertAfter, Delete
        let (replaced, aff_r) = patch_markdown_slide(
            &split_md,
            1,
            SlidePatchAction::Replace("# Updated Cover\n\nNew subtitle."),
        )
        .expect("replace");
        assert_eq!(aff_r, vec![1]);
        assert!(replaced.contains("# Updated Cover") && !replaced.contains("# Cover Title"));

        let (inserted, aff_i) = patch_markdown_slide(
            &replaced,
            1,
            SlidePatchAction::InsertAfter("# Inserted Summary\n\n- Key point"),
        )
        .expect("insert_after");
        assert_eq!(aff_i, vec![2]);
        assert!(inserted.contains("# Inserted Summary"));

        let (deleted, aff_d) = patch_markdown_slide(&inserted, 2, SlidePatchAction::Delete).expect("delete");
        assert!(aff_d.is_empty());
        assert!(!deleted.contains("# Inserted Summary"));
    }

    #[test]
    fn slide_auto_layout_vault_tech_review_deck_end_to_end() {
        use crate::base_view::{
            BaseObjectKind, PropertySourceLayer, PropertyValue, VaultObjectRecord,
            evaluate_base_view, render_vault_tech_review_deck, synthesize_instant_base,
        };

        let mut adr = VaultObjectRecord {
            path: "docs/adr/015-pure-rust-ooxml.md".into(),
            title: "Pure-Rust OOXML Engine".into(),
            kind: BaseObjectKind::Markdown,
            doc_type: Some("adr".into()),
            sidecar_path: None,
            size_bytes: 1200,
            modified_epoch: 0,
            tags: vec!["adr".into(), "architecture".into()],
            properties: std::collections::BTreeMap::new(),
        };
        adr.insert_property("doc_type", PropertyValue::Text("adr".into()), PropertySourceLayer::Frontmatter);
        adr.insert_property("id", PropertyValue::Text("ADR-015".into()), PropertySourceLayer::Frontmatter);
        adr.insert_property("status", PropertyValue::Text("ACCEPTED".into()), PropertySourceLayer::Frontmatter);
        adr.insert_property("latency_ms", PropertyValue::Number(18.0), PropertySourceLayer::Frontmatter);
        adr.insert_property(
            "context",
            PropertyValue::Text("Need zero-dependency slide generation in WASM.".into()),
            PropertySourceLayer::Frontmatter,
        );
        adr.insert_property(
            "decision",
            PropertyValue::Text("Adopt pure-Rust OOXML layout engine.".into()),
            PropertySourceLayer::Frontmatter,
        );

        let mut inc = VaultObjectRecord {
            path: "docs/incidents/042-edge-cache.md".into(),
            title: "Edge Cache Stampede".into(),
            kind: BaseObjectKind::Markdown,
            doc_type: Some("incident".into()),
            sidecar_path: None,
            size_bytes: 900,
            modified_epoch: 0,
            tags: vec!["incident".into()],
            properties: std::collections::BTreeMap::new(),
        };
        inc.insert_property("doc_type", PropertyValue::Text("incident".into()), PropertySourceLayer::Frontmatter);
        inc.insert_property("id", PropertyValue::Text("INC-042".into()), PropertySourceLayer::Frontmatter);
        inc.insert_property("status", PropertyValue::Text("RESOLVED".into()), PropertySourceLayer::Frontmatter);
        inc.insert_property("severity", PropertyValue::Text("SEV-2".into()), PropertySourceLayer::Frontmatter);
        inc.insert_property("mttd", PropertyValue::Text("4 min".into()), PropertySourceLayer::Frontmatter);
        inc.insert_property("mttr", PropertyValue::Text("21 min".into()), PropertySourceLayer::Frontmatter);
        inc.insert_property("latency_ms", PropertyValue::Number(420.0), PropertySourceLayer::Frontmatter);
        inc.insert_property(
            "action",
            PropertyValue::Text("Add singleflight cache coalescing.".into()),
            PropertySourceLayer::Frontmatter,
        );

        let objects = vec![inc, adr];
        let mut spec = synthesize_instant_base(&objects, None);
        spec.title = "Engineering Review Vault".into();
        let eval = evaluate_base_view(&objects, &spec, None, "");
        let md = render_vault_tech_review_deck(&eval, &objects, None, None, Some("status"));

        let pptx = import_markdown_to_pptx_bytes(md.as_bytes()).expect("compile vault tech review deck");
        let deck = crate::read(&pptx).expect("read vault tech review pptx");
        assert!(deck.slides.len() >= 6, "expected >= 6 slides, got {}", deck.slides.len());

        let all_text: String = deck
            .slides
            .iter()
            .flat_map(|s| s.shapes.iter())
            .filter_map(|sh| sh.text_body())
            .map(|b| b.text())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(all_text.contains("Engineering Review Vault"), "all_text={all_text}");
        assert!(all_text.contains("[TREE]") && all_text.contains("015-pure-rust-ooxml.md"), "missing tree: {all_text}");
        assert!(all_text.contains("23.3x faster"), "missing auto bench speedup: {all_text}");
        assert!(all_text.contains("ADR-015") && all_text.contains("ACCEPTED"), "missing ADR: {all_text}");
        assert!(all_text.contains("INC-042") && all_text.contains("SEV-2") && all_text.contains("21 min"), "missing incident: {all_text}");
        assert!(deck.slides[0].notes.contains("docs/adr/015-pure-rust-ooxml.md"));

        for (idx, slide) in deck.slides.iter().enumerate() {
            let diags = slide_layout::diagnose_slide_layout_with_size(slide, idx, deck.slide_size);
            let geom: Vec<_> = diags
                .iter()
                .filter(|d| matches!(d.kind, "out_of_bounds" | "shape_overlap" | "text_overflow"))
                .collect();
            assert!(geom.is_empty(), "vault tech review slide {} had geometric issues: {:?}", idx + 1, geom);
        }
    }

    #[test]
    fn slide_auto_layout_brand_yaml_in_memory_icons_handout_and_roadmap() {
        let brand_yaml = "\
primary: \"#7C3AED\"
secondary: \"#059669\"
text: \"#111827\"
surface: \"#FFFFFF\"
heading_font: \"Noto Sans JP\"
body_font: \"Noto Sans JP\"
";
        let md = "\
---
marp: true
design_system: ./brand.yaml
vars:
  release: \"v1.0\"
---

# Single-Source {{vars.release}} Roadmap

Key executive summary for projected slides.

:::notes
Mention our Q3 WASM milestone verbally.
:::

:::handout
## Detailed Engineering Appendix (Handout Only)

This detailed specification paragraph appears in the exported DOCX/PDF handout, not on the projected slide.
:::

---

# 2026 Delivery Roadmap

```roadmap
title: soraneDocs {{vars.release}} Release Plan
periods: [Q1, Q2, Q3, Q4]
lanes:
  - label: Core Engine
    color: blue
    items:
      - { label: Auto-Layout & OMML, start: 1, span: 2 }
      - { label: WASM CSP Packs, start: 3, span: 2, milestone: true }
  - label: AI & Vault
    color: green
    items:
      - { label: Live Base & MCP, start: 2, span: 2 }
      - { label: Surgical Self-Heal, start: 4, span: 1, milestone: true }
```

---

# In-Memory WASM CSP Architecture

```arch
zones:
  - id: edge
    label: Edge
    nodes:
      - { id: w, label: API Worker, sub: Cloudflare, icon: cf:workers }
  - id: core
    label: Core
    nodes:
      - { id: f, label: Render Fn, sub: AWS Lambda, icon: aws:lambda }
edges:
  - w -> f: HTTPS
```
";
        let mut mem_icons = std::collections::BTreeMap::new();
        mem_icons.insert(
            ".sorane/icons/cf/workers.svg".to_string(),
            br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><circle cx="32" cy="32" r="28" fill="#F38020"/></svg>"##.to_vec(),
        );

        // 1. PPTX path: in-memory brand.yaml + in-memory CSP icon + :::handout stripped + :::notes kept + ```roadmap rendered
        let opened_pptx = open_markdown_presentation_with_in_memory_assets(
            md.as_bytes().to_vec(),
            None,
            None,
            Some(&mem_icons),
            Some(brand_yaml),
        )
        .expect("open pptx with in-memory assets");
        assert_eq!(opened_pptx.presentation.slides.len(), 3);
        assert!(
            opened_pptx
                .presentation
                .theme_colors
                .iter()
                .any(|(slot, rgb)| slot == "accent1" && *rgb == ibis_doc_model::Rgb::from_rgb(0x7C, 0x3A, 0xED)),
            "expected brand.yaml primary #7C3AED in theme_colors"
        );
        assert!(opened_pptx.presentation.slides[0].notes.contains("Q3 WASM milestone"));

        let s1_text: String = opened_pptx.presentation.slides[0]
            .shapes
            .iter()
            .filter_map(|s| s.text_body())
            .map(|b| b.text())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(s1_text.contains("Single-Source v1.0 Roadmap"), "s1={s1_text}");
        assert!(!s1_text.contains("Handout Only"), ":::handout must be omitted from slides: {s1_text}");

        let s2_text: String = opened_pptx.presentation.slides[1]
            .shapes
            .iter()
            .filter_map(|s| s.text_body())
            .map(|b| b.text())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(
            s2_text.contains("Q1")
                && s2_text.contains("Q4")
                && s2_text.contains("Core Engine")
                && s2_text.contains("◆ WASM CSP Packs"),
            "s2={s2_text}"
        );

        let s3_pics = opened_pptx.presentation.slides[2]
            .shapes
            .iter()
            .filter(|s| matches!(s.kind, ShapeKind::Picture(_)))
            .count();
        assert_eq!(s3_pics, 1, "expected in-memory cf:workers SVG embedded as Picture");

        for (idx, slide) in opened_pptx.presentation.slides.iter().enumerate() {
            let diags = slide_layout::diagnose_slide_layout_with_size(
                slide,
                idx,
                opened_pptx.presentation.slide_size,
            );
            let geom: Vec<_> = diags
                .iter()
                .filter(|d| matches!(d.kind, "out_of_bounds" | "shape_overlap" | "text_overflow"))
                .collect();
            assert!(geom.is_empty(), "slide {} had geometric issues: {geom:?}", idx + 1);
        }

        // 2. DOCX handout path: :::handout INCLUDED, :::notes OMITTED, vars expanded, brand.yaml loaded from disk
        let tmp = tempfile::tempdir().expect("tempdir");
        std::fs::write(tmp.path().join("brand.yaml"), brand_yaml).expect("write brand.yaml");
        let opened_docx = open_markdown_with_design_system_dirs(
            md.as_bytes().to_vec(),
            Some(tmp.path()),
            None,
        )
        .expect("open docx handout");
        let flow_text = opened_docx
            .presentation
            .flow
            .as_deref()
            .expect("flow")
            .body
            .iter()
            .filter_map(|b| match b {
                Block::Paragraph(p) => Some(flow_paragraph_plain_text(p)),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(flow_text.contains("Detailed Engineering Appendix (Handout Only)"), "missing handout in DOCX: {flow_text}");
        assert!(flow_text.contains("Single-Source v1.0 Roadmap"), "vars not expanded in DOCX: {flow_text}");
        assert!(!flow_text.contains("Q3 WASM milestone"), ":::notes must be stripped from DOCX: {flow_text}");
    }

    #[test]
    fn slide_auto_layout_dynamic_motion_showcase_wordcloud_bar_race_chart_and_trace() {
        use ibis_doc_model::animation::{AnimationClass, AnimationLook, AnimationTrigger};
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../www/samples/dynamic-motion-showcase.md");
        let md = std::fs::read(&path).expect("read dynamic-motion-showcase.md");
        let opened = open_markdown_presentation(md).expect("build dynamic showcase pptx");
        let deck = &opened.presentation;

        // 11 authored slides: bar-race (1->4) + code-morph (1->3) + arch tour (1->4) => 19 slides total!
        assert_eq!(deck.slides.len(), 19, "bar-race(4) + code-morph(3) + arch tour(4) should expand to 19 slides");

        // Slide 1 (index 1): wordcloud with Zoom cascade + Emphasis::Scale pulse
        let wc = &deck.slides[1];
        let zoom_count = wc
            .animations
            .iter()
            .filter(|a| a.class == AnimationClass::Entrance && a.look == AnimationLook::Zoom)
            .count();
        let pulse_count = wc
            .animations
            .iter()
            .filter(|a| a.class == AnimationClass::Emphasis && matches!(a.look, AnimationLook::Scale(_, _)))
            .count();
        assert!(zoom_count >= 10, "expected >=10 staggered Zoom word animations, got {zoom_count}");
        assert_eq!(pulse_count, 3, "expected 3 top-word emphasis pulses");

        // Slides 2..=5: 4 auto-Morph bar-race frames
        for frame_idx in 2..=5 {
            let s = &deck.slides[frame_idx];
            assert!(
                s.shape_names.values().any(|n| n == "!!race-bar-rust"),
                "bar-race frame {frame_idx} missing !!race-bar-rust morph name"
            );
            assert!(
                s.shape_names.values().any(|n| n == "!!race-period"),
                "bar-race frame {frame_idx} missing !!race-period morph name"
            );
            assert_eq!(
                s.transition.as_ref().and_then(|t| t.after),
                Some(1400),
                "bar-race frame {frame_idx} should carry auto_advance_ms=1400"
            );
            if frame_idx > 2 {
                assert_eq!(
                    s.transition.as_ref().map(|t| t.effect.as_str()),
                    Some("morph"),
                    "bar-race frame {frame_idx} should use morph transition"
                );
            }
        }

        // Slide 6: animated-chart (staggered Wipe bars + target line + Zoom peak callout)
        let ac = &deck.slides[6];
        let wipe_count = ac
            .animations
            .iter()
            .filter(|a| a.class == AnimationClass::Entrance && matches!(a.look, AnimationLook::Wipe(_)))
            .count();
        assert!(wipe_count >= 7, "expected >=7 Wipe animations (6 bars + target line), got {wipe_count}");

        // Slide 7: waterfall chart
        let wf = &deck.slides[7];
        assert!(
            wf.animations.iter().filter(|a| matches!(a.look, AnimationLook::Wipe(_))).count() >= 6,
            "expected >=6 waterfall Wipe animations"
        );

        // Slide 8: arch with trace: glowing packet orbs flying along Path::Motion
        let tr = &deck.slides[8];
        let motion_count = tr
            .animations
            .iter()
            .filter(|a| a.class == AnimationClass::Path && matches!(a.look, AnimationLook::Motion(_, _)))
            .count();
        assert_eq!(motion_count, 6, "expected 6 Motion hops (3 forward + 3 return)");

        // Slides 9..=11: 3 code-morph slides sharing !!code-window + !!code-* line Morph IDs
        for cm_idx in 9..=11 {
            let s = &deck.slides[cm_idx];
            assert!(
                s.shape_names.values().any(|n| n == "!!code-window"),
                "code-morph step {cm_idx} missing !!code-window"
            );
            assert!(
                s.shape_names.values().filter(|n| n.starts_with("!!code-")).count() >= 7,
                "code-morph step {cm_idx} should tag code lines with !!code-* morph names"
            );
            if cm_idx > 9 {
                assert_eq!(
                    s.transition.as_ref().map(|t| t.effect.as_str()),
                    Some("morph"),
                    "code-morph step {cm_idx} should use morph transition"
                );
            }
        }

        // Slide 12: interactive quiz with OnShapeClick triggers
        let qz = &deck.slides[12];
        let click_triggered = qz
            .animations
            .iter()
            .filter(|a| matches!(a.trigger, AnimationTrigger::OnShapeClick(_)))
            .count();
        assert!(click_triggered >= 9, "expected >=9 OnShapeClick quiz animations, got {click_triggered}");

        // Slide 13: animated sankey with staggered Wipe nodes & flow ribbons
        let sk = &deck.slides[13];
        let sk_wipes = sk
            .animations
            .iter()
            .filter(|a| matches!(a.look, AnimationLook::Wipe(_)))
            .count();
        assert!(sk_wipes >= 8, "expected >=8 sankey Wipe animations, got {sk_wipes}");

        // Slide 14: animated typewriter terminal (per-paragraph Wipe + Fade)
        let tm = &deck.slides[14];
        let para_anims = tm.animations.iter().filter(|a| a.paragraph.is_some()).count();
        assert_eq!(para_anims, 6, "expected 6 per-line terminal typewriter animations");

        // Slides 15..=18: 4 arch tour slides (Overview -> Edge -> Core Engine -> Storage) with Morph!
        for tour_idx in 15..=18 {
            let s = &deck.slides[tour_idx];
            assert!(
                s.shape_names.values().any(|n| n == "!!arch-zone-0"),
                "arch tour frame {tour_idx} missing !!arch-zone-0 morph name"
            );
            assert!(
                s.shape_names.values().any(|n| n.starts_with("!!arch-node-")),
                "arch tour frame {tour_idx} missing !!arch-node-* morph names"
            );
            if tour_idx > 15 {
                assert_eq!(
                    s.transition.as_ref().map(|t| t.effect.as_str()),
                    Some("morph"),
                    "arch tour frame {tour_idx} should use morph transition"
                );
            }
        }

        // Zero geometric layout issues across ALL 19 slides
        for (idx, slide) in deck.slides.iter().enumerate() {
            let diags = slide_layout::diagnose_slide_layout_with_size(slide, idx, deck.slide_size);
            let geom: Vec<_> = diags
                .iter()
                .filter(|d| matches!(d.kind, "out_of_bounds" | "shape_overlap" | "text_overflow"))
                .collect();
            assert!(
                geom.is_empty(),
                "dynamic showcase slide {} had geometric issues: {geom:?}",
                idx + 1
            );
        }

        // Full PPTX save round-trip succeeds cleanly
        let pptx_bytes = opened
            .source
            .save(&opened.presentation, crate::SaveOptions::default())
            .expect("save dynamic showcase pptx");
        assert!(pptx_bytes.len() > 25_000, "saved pptx unexpectedly small");

        // Also verify Engineering Vault Markdown Expressiveness Showcase (brand.yaml + tour + code-morph + handout)
        let vault_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../docs/samples/engineering-vault");
        let vault_md = std::fs::read(vault_dir.join("markdown-expressiveness-showcase.md"))
            .expect("read vault showcase");
        let vault_opened = open_markdown_presentation_with_design_system_dirs(
            vault_md,
            Some(&vault_dir),
            None,
        )
        .expect("build vault showcase pptx");
        assert!(
            vault_opened.presentation.slides.len() >= 11,
            "expected expanded vault showcase slides, got {}",
            vault_opened.presentation.slides.len()
        );
        for (idx, slide) in vault_opened.presentation.slides.iter().enumerate() {
            let diags = slide_layout::diagnose_slide_layout_with_size(
                slide,
                idx,
                vault_opened.presentation.slide_size,
            );
            let geom: Vec<_> = diags
                .iter()
                .filter(|d| matches!(d.kind, "out_of_bounds" | "shape_overlap" | "text_overflow"))
                .collect();
            assert!(
                geom.is_empty(),
                "vault showcase slide {} had geometric issues: {geom:?}",
                idx + 1
            );
        }
    }

    #[test]
    fn markdown_spec_blocks_docx_and_diagnostics_end_to_end() {
        let md = r#"# オンライン申請システム 画面・運用設計書

## 要件一覧
| ID | 内容 |
| --- | --- |
| REQ-001 | 申請者名の入力と検証 |
| REQ-002 | 受付完了画面への遷移 |
| REQ-003 | 監査ログの永続化 |

## 改版履歴
```rev-history
revisions:
  - { version: "1.0", date: "2026-12-07", author: "DX推進課", summary: "初版作成", approver: "課長" }
approvals:
  prepared: "山田"
  reviewed: "佐藤"
  approved: "鈴木"
```

## 画面モック & 画面項目定義
```browser html annotate=true width=480 height=180
<form style="padding:12px;font-family:sans-serif">
  <label>申請者名 <input data-spec-id="F-01" type="text" /></label>
  <button data-spec-id="B-01" type="submit">申請を送信</button>
  <button data-spec-id="B-99" type="button">下書き</button>
</form>
```

```ui-spec
screen_id: SCR-001
title: オンライン申請入力
route: /apply/new
roles: [citizen, clerk]
items:
  - { id: F-01, label: 申請者名, type: text, required: true, max_length: 60, bind: "submitApplication.applicantName", req: REQ-001 }
  - { id: B-01, label: 申請を送信, type: button, action: "POST /applications", next: SCR-002, req: REQ-002 }
  - { id: F-99, label: 孤立項目, type: text, req: REQ-999 }
```

## RACI / SLO / STRIDE / ADR（DOCX ネイティブ表）
```raci
roles: [DX課, 原課, 運用]
tasks:
  - name: 要件承認
    assignments: { DX課: A, 原課: R, 運用: C }
```

```slo
service: 申請API
window: 30d
objectives:
  - { name: 可用性, indicator: "2xx/5xx ratio", target: "99.9%", budget: "43m/month" }
```

```stride
component: 申請API
threats:
  - { category: Tampering, threat: 申請内容改ざん, severity: High, mitigation: COSE署名付与, status: Mitigated }
```

```adr
id: ADR-001
title: 純RustによるOOXML直接生成
status: ACCEPTED
context: 外部バイナリ依存を排除したい
decision: ibis-formatsで直接生成する
```
"#;

        // 1. Open as DOCX and verify every structured block became a native Block::Table (and browser html rendered PNG with annotate=true)
        let opened = open_markdown(md.as_bytes().to_vec()).expect("open spec markdown as docx");
        let flow = opened.presentation.flow.as_deref().expect("flow");
        let table_count = flow
            .body
            .iter()
            .filter(|b| matches!(b, Block::Table(_)))
            .count();
        assert!(
            table_count >= 7,
            "expected >=7 native DOCX tables (req + rev-history + ui-spec + raci + slo + stride + adr), got {table_count}"
        );
        let saved_docx = opened
            .source
            .save(&opened.presentation, crate::SaveOptions::default())
            .expect("save spec docx");
        assert!(saved_docx.len() > 8_000, "saved spec docx unexpectedly small");

        // 2. Run spec_diagnose and verify all 4 cross-check rules fire accurately
        let report = diagnose_markdown_specification(md, None, None);
        assert_eq!(report.browser_spec_ids, vec!["B-01", "B-99", "F-01"]);
        assert_eq!(report.ui_spec_ids, vec!["B-01", "F-01", "F-99"]);
        assert!(
            report.diagnostics.iter().any(|d| d.kind == "undocumented_ui_control" && d.message.contains("B-99")),
            "expected undocumented_ui_control for B-99: {:?}",
            report.diagnostics
        );
        assert!(
            report.diagnostics.iter().any(|d| d.kind == "orphan_ui_spec_item" && d.message.contains("F-99")),
            "expected orphan_ui_spec_item for F-99: {:?}",
            report.diagnostics
        );
        assert!(
            report.diagnostics.iter().any(|d| d.kind == "untraced_requirement" && d.message.contains("REQ-003")),
            "expected untraced_requirement for REQ-003: {:?}",
            report.diagnostics
        );
        assert!(
            report.diagnostics.iter().any(|d| d.kind == "undefined_requirement" && d.message.contains("REQ-999")),
            "expected undefined_requirement for REQ-999: {:?}",
            report.diagnostics
        );

        // 3. In-memory src= external spec inlining for WASM / GitHub Vault
        let mut vault = std::collections::BTreeMap::new();
        vault.insert(
            "api/openapi.yaml".to_owned(),
            "openapi: 3.0.3\ninfo:\n  title: Demo\n  version: 1.0.0\npaths: {}\n".to_owned(),
        );
        let split_md = "# API\n\n```openapi src=api/openapi.yaml\n```\n";
        let inlined = inline_external_spec_sources(split_md, &vault).expect("inline src=");
        assert!(inlined.contains("openapi: 3.0.3"), "inlined content missing: {inlined}");
        assert!(!inlined.contains("src=api/openapi.yaml"), "src= token should be stripped");
    }

    #[test]
    fn markdown_faq_dataset_and_spec_redline_docx_end_to_end() {
        use faq_dataset::*;
        // --- Step 3: Municipal FAQ Vault <-> XLSX <-> soraneSites JSON-LD + Linter ---
        let vault_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../docs/samples/municipal-faq-vault");
        let mut vault_records = Vec::new();
        for rel in [
            "tax/FAQ-TAX-001.md",
            "welfare/FAQ-WEL-001.md",
            "resident/FAQ-RES-001.md",
        ] {
            let raw = std::fs::read_to_string(vault_root.join(rel)).expect("read sample faq");
            let rec = parse_faq_markdown(&raw).expect("parse sorane-faq/0.1");
            // Round-trip Markdown serialization
            let round = parse_faq_markdown(&serialize_faq_markdown(&rec)).expect("reparse faq");
            assert_eq!(round.faq_id, rec.faq_id);
            assert_eq!(round.question, rec.question);
            vault_records.push(rec);
        }
        assert_eq!(vault_records.len(), 3);

        // Export department slice ("市民税課") -> XLSX -> re-import -> edit & add -> ID-keyed merge!
        let dept_xlsx = export_faq_dataset_xlsx(&vault_records, Some("市民税課"))
            .expect("export dept xlsx");
        let mut imported = import_faq_dataset_xlsx(&dept_xlsx).expect("import dept xlsx");
        assert_eq!(imported.len(), 1);
        assert_eq!(imported[0].faq_id, "FAQ-TAX-001");
        imported[0].answer = "オンライン申請で 24 時間受付（手数料 200 円へ改定）。".to_owned();
        let mut added = imported[0].clone();
        added.faq_id = "FAQ-TAX-002".to_owned();
        added.question = "納税証明書の申請方法は？".to_owned();
        imported.push(added);

        let merged = merge_faq_records(&vault_records, &imported);
        assert_eq!(merged.updated_ids, vec!["FAQ-TAX-001"]);
        assert_eq!(merged.added_ids, vec!["FAQ-TAX-002"]);
        assert_eq!(merged.merged.len(), 4, "other departments must remain untouched");

        // Publish soraneSites Schema.org FAQPage JSON-LD (only approved + public!)
        let jsonld = export_faq_schema_org_jsonld(&merged.merged, "https://docs.sorane.dev/faq");
        assert!(jsonld.contains("\"@type\": \"FAQPage\""), "missing FAQPage: {jsonld}");
        assert!(jsonld.contains("FAQ-TAX-001"), "approved FAQ should be published");
        assert!(jsonld.contains("FAQ-WEL-001"), "approved welfare FAQ should be published");
        assert!(!jsonld.contains("FAQ-RES-001"), "in-review FAQ must NOT be published yet");

        // Search JSON & printable handbook -> DOCX
        let search_json = export_faq_search_index_json(&merged.merged);
        assert!(search_json.contains("FAQ-TAX-001"));
        let handbook_md = export_faq_handbook_markdown(&merged.merged, "市民向け FAQ 集");
        let handbook_docx = open_markdown(handbook_md.into_bytes()).expect("handbook docx");
        assert!(handbook_docx.presentation.flow.is_some());

        // FAQ Linter checks: duplicate question, expired FAQ, PII leak
        let mut dirty = merged.merged.clone();
        let mut dup = dirty[0].clone();
        dup.faq_id = "FAQ-DUP-999".to_owned();
        dup.department = "別課".to_owned();
        dup.status = "approved".to_owned();
        dup.expires_at = "2025-03-31".to_owned();
        dup.answer = "担当 personal.user@example.com まで 123456789012 を送付".to_owned();
        dirty.push(dup);
        let issues = lint_faq_dataset(&dirty, "2026-12-07");
        assert!(issues.iter().any(|i| i.kind == "duplicate_question"), "missing duplicate_question: {issues:?}");
        assert!(issues.iter().any(|i| i.kind == "expired_faq"), "missing expired_faq: {issues:?}");
        assert!(issues.iter().any(|i| i.kind == "possible_pii_in_public_faq"), "missing pii warning: {issues:?}");

        // --- Step 4: Markdown Spec Diff -> Native Word Track Changes DOCX (w:ins / w:del) ---
        let v1 = "# 画面仕様書\n\n申請者名は最大 40 文字まで入力可能とする。\n\n```ui-spec\nscreen_id: SCR-001\nitems:\n  - { id: F-01, label: 申請者名, type: text, required: true, max_length: 40 }\n```\n";
        let v2 = "# 画面仕様書\n\n申請者名は最大 60 文字まで入力可能とする。\n\n```ui-spec\nscreen_id: SCR-001\nitems:\n  - { id: F-01, label: 申請者名, type: text, required: true, max_length: 60 }\n```\n";
        let redline_docx = export_markdown_spec_redline_docx(
            v1,
            v2,
            "DX推進課",
            "2026-12-07T00:00:00Z",
            None,
        )
        .expect("export track changes redline docx");
        let pkg = ibis_ooxml::Package::open(redline_docx).expect("open redline docx zip");
        let doc_xml = String::from_utf8(pkg.read("word/document.xml").expect("document.xml")).expect("utf8");
        assert!(doc_xml.contains("<w:ins "), "expected native <w:ins> track change in redline DOCX");
        assert!(doc_xml.contains("<w:del "), "expected native <w:del> track change in redline DOCX");
        assert!(doc_xml.contains("DX推進課"), "expected author attribution in track changes");
    }

    #[test]
    fn markdown_dogfood_software_spec_showcase_and_extension_architecture_pass_diagnostics() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for (rel, min_tables) in [
            ("www/samples/software-spec-showcase.md", 11usize),
            ("docs/design/sorane-extension-architecture.md", 8usize),
        ] {
            let text = std::fs::read_to_string(root.join(rel))
                .unwrap_or_else(|e| panic!("read {rel}: {e}"));
            let report = diagnose_markdown_specification(&text, Some(&root), None);
            assert!(
                report.diagnostics.is_empty(),
                "{rel} must have 0 spec diagnostics, got: {:?}",
                report.diagnostics
            );
            let opened = open_markdown(text.into_bytes())
                .unwrap_or_else(|e| panic!("open {rel} as docx: {e:?}"));
            let flow = opened.presentation.flow.as_deref().expect("flow");
            let tables = flow
                .body
                .iter()
                .filter(|b| matches!(b, Block::Table(_)))
                .count();
            assert!(
                tables >= min_tables,
                "{rel} expected >={min_tables} native DOCX tables, got {tables}"
            );
            let docx = opened
                .source
                .save(&opened.presentation, crate::SaveOptions::default())
                .unwrap_or_else(|e| panic!("save {rel} docx: {e:?}"));
            assert!(docx.len() > 8_000, "{rel} saved docx unexpectedly small");
        }
        // Also verify the Web gallery international standards & protocol showcase
        let std_rel = "www/samples/standards-protocol-showcase.md";
        let std_text = std::fs::read_to_string(root.join(std_rel))
            .unwrap_or_else(|e| panic!("read {std_rel}: {e}"));
        let spec_rep = diagnose_markdown_specification(&std_text, Some(&root), None);
        assert!(
            spec_rep.diagnostics.is_empty(),
            "{std_rel} spec diagnostics: {:?}",
            spec_rep.diagnostics
        );
        let std_rep = standards::diagnose_standards_document(&std_text);
        assert!(
            std_rep.diagnostics.is_empty(),
            "{std_rel} standards diagnostics: {:?}",
            std_rep.diagnostics
        );
        let xml = standards::export_ietf_xml2rfc_v3(&std_text).expect("xml2rfc v3 export");
        assert!(xml.contains("<bcp14>MUST</bcp14>"));
        assert!(xml.contains("draft-sorane-cose-doc-00"));
        let opened = open_markdown(std_text.into_bytes()).expect("open standards showcase");
        let docx = opened
            .source
            .save(&opened.presentation, crate::SaveOptions::default())
            .expect("save standards showcase docx");
        assert!(docx.len() > 8_000);
    }

    #[test]
    fn markdown_international_standards_s1_s2_s3_end_to_end() {
        use standards::*;
        let vault = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../docs/samples/standards-vault");

        // --- Phase S1: All 3 SDO sample drafts pass diagnose_standards_document with 0 warnings & export clean DOCX ---
        for (file, expected_profile, min_tables) in [
            ("iso-wd-document-provenance.md", "iso-iec", 3usize),
            ("draft-sorane-cose-doc-00.md", "ietf-rfc", 2usize),
            ("itu-t-sg17-contribution.md", "itu-t", 2usize),
        ] {
            let text = std::fs::read_to_string(vault.join(file)).expect("read std sample");
            let report = diagnose_standards_document(&text);
            assert_eq!(report.profile, expected_profile);
            assert!(
                report.diagnostics.is_empty(),
                "{file} must have 0 standards diagnostics, got: {:?}",
                report.diagnostics
            );
            let opened = open_markdown(text.into_bytes()).expect("open std sample as docx");
            let flow = opened.presentation.flow.as_deref().expect("flow");
            let tables = flow.body.iter().filter(|b| matches!(b, Block::Table(_))).count();
            assert!(tables >= min_tables, "{file} expected >={min_tables} tables, got {tables}");
            let docx = opened
                .source
                .save(&opened.presentation, crate::SaveOptions::default())
                .expect("save std docx");
            assert!(docx.len() > 6_000);
        }

        // SDO Normative Linter negative tests (ISO MUST violation, shall inside NOTE, undefined ref, undefined ABNF rule)
        let bad_iso = "\
---
standard_profile: iso-iec
---
# Bad Draft

## 1 Scope
Systems MUST follow [[RFC9999]].
NOTE Implementations shall not do this.

```abnf
msg = missing-rule 1*DIGIT
```
";
        let bad_rep = diagnose_standards_document(bad_iso);
        assert!(bad_rep.diagnostics.iter().any(|d| d.kind == "iso_forbids_must"));
        assert!(bad_rep.diagnostics.iter().any(|d| d.kind == "iso_shall_in_note_or_example"));
        assert!(bad_rep.diagnostics.iter().any(|d| d.kind == "undefined_reference"));
        assert!(bad_rep.diagnostics.iter().any(|d| d.kind == "abnf_undefined_rule"));

        // --- Phase S2: ISO/IEC Ballot Commenting Template XLSX <-> Vault sync ---
        let comments = vec![
            BallotComment {
                comment_id: "JP-001".to_owned(),
                mb_nc: "JP".to_owned(),
                line_number: "42".to_owned(),
                clause: "4".to_owned(),
                element: "Paragraph 1".to_owned(),
                comment_type: "te".to_owned(),
                comment: "Clarify offline trust anchor caching.".to_owned(),
                proposed_change: "Add optional caching clause.".to_owned(),
                disposition: "Pending".to_owned(),
                observations: String::new(),
            },
            BallotComment {
                comment_id: "US-001".to_owned(),
                mb_nc: "US".to_owned(),
                line_number: "18".to_owned(),
                clause: "2".to_owned(),
                element: "Table 1".to_owned(),
                comment_type: "ed".to_owned(),
                comment: "Update RFC 9052 year.".to_owned(),
                proposed_change: "Change to 2022.".to_owned(),
                disposition: "Pending".to_owned(),
                observations: String::new(),
            },
        ];
        let xlsx = export_iso_ballot_comments_xlsx(&comments, Some("te")).expect("export te xlsx");
        let mut imported = import_iso_ballot_comments_xlsx(&xlsx).expect("import te xlsx");
        assert_eq!(imported.len(), 1);
        assert_eq!(imported[0].comment_id, "JP-001");
        imported[0].disposition = "Accepted".to_owned();
        imported[0].observations = "Added ICS-02 optional caching requirement.".to_owned();
        let merged = merge_ballot_comments(&comments, &imported);
        assert_eq!(merged.updated_ids, vec!["JP-001"]);
        assert_eq!(merged.merged.len(), 2);

        // --- Phase S3: IETF xml2rfc v3 XML Exporter (with <bcp14>, <xref>, ASCII bitfield, split references) ---
        let ietf_md = std::fs::read_to_string(vault.join("draft-sorane-cose-doc-00.md"))
            .expect("read ietf draft");
        let rfc_xml = export_ietf_xml2rfc_v3(&ietf_md).expect("export xml2rfc v3");
        assert!(rfc_xml.contains("<rfc "), "missing <rfc> root");
        assert!(rfc_xml.contains("version=\"3\""), "expected xml2rfc v3");
        assert!(rfc_xml.contains("<bcp14>MUST</bcp14>"), "expected <bcp14>MUST</bcp14>");
        assert!(rfc_xml.contains("<xref target=\"RFC2119\"/>"), "expected <xref target=\"RFC2119\"/>");
        assert!(rfc_xml.contains("<artwork type=\"ascii-art\">"), "expected ASCII bitfield artwork");
        assert!(rfc_xml.contains("PayloadLen"), "expected bitfield field in ASCII artwork");
        assert!(rfc_xml.contains("<sourcecode type=\"cddl\">"), "expected CDDL sourcecode");
        assert!(rfc_xml.contains("Normative References"), "expected Normative References");
        assert!(rfc_xml.contains("Informative References"), "expected Informative References");
    }

    #[test]
    fn markdown_ascii_art_state_table_non_rest_contracts_and_test_vectors() {
        let md = r#"# Protocol & System Contract Specification

## 1. IETF RFC Packet Diagram (`ascii-art`)
```ascii-art
 0                   1                   2                   3
 0 1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9 0 1
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
|Ver|  Flags  |    Profile    |           PayloadLen            |
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
|                        Sequence Number                        |
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
```

## 2. Box-and-Arrow Architecture (`aasvg`)
```aasvg
+------------+     HTTPS     +-------------+
|   Client   | ------------> |  Edge API   |
+------------+               +-------------+
                                    |
                                    v
                             +-------------+
                             |  Vault DB   |
                             +-------------+
```

## 3. State Transition Table (`state-table`)
```state-table
initial: Draft
states: [Draft, InReview, Approved, OrphanState]
events: [submit, approve, reject]
transitions:
  - { from: Draft, event: submit, to: InReview, action: "notify reviewers" }
  - { from: InReview, event: approve, to: Approved, action: "publish" }
  - { from: InReview, event: reject, to: Draft, action: "request edits" }
```

## 4. gRPC / Protobuf (`protobuf`)
```protobuf
syntax = "proto3";
service IntakeService {
  rpc SubmitApplication(SubmitRequest) returns (SubmitResponse);
}
message SubmitRequest {
  string applicant_name = 1;
  bytes cose_envelope = 2;
}
```

## 5. GraphQL (`graphql`)
```graphql
type Query {
  application(id: ID!): Application
}
type Application {
  id: ID!
  status: String!
}
```

## 6. AsyncAPI (`asyncapi`)
```asyncapi
asyncapi: "2.6.0"
channels:
  applications.submitted:
    publish:
      summary: "Emitted when an application is accepted"
      message:
        name: ApplicationSubmittedEvent
```

## 7. Crypto Test Vectors (`test-vectors`)
```test-vectors
suite: "COSE Detached Digest v1"
algorithm: "SHA-256"
vectors:
  - id: "TV-01"
    description: "Empty payload digest"
    input: ""
    expected: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
```
"#;

        // 1. Open as DOCX: verify 2 SVG diagrams (RFC packet + box-arrow) and 5 native tables
        let opened = open_markdown(md.as_bytes().to_vec()).expect("open protocol spec docx");
        let svg_count = opened
            .presentation
            .media
            .iter()
            .filter(|m| matches!(m.format, ibis_doc_model::MediaFormat::Svg))
            .count();
        assert_eq!(svg_count, 2, "expected 2 rendered ASCII Art SVGs (RFC packet + box-arrow)");
        let svg_texts: Vec<String> = opened
            .presentation
            .media
            .iter()
            .filter(|m| matches!(m.format, ibis_doc_model::MediaFormat::Svg))
            .map(|m| String::from_utf8_lossy(&m.data).into_owned())
            .collect();
        assert!(svg_texts[0].contains("PayloadLen") && svg_texts[0].contains("Sequence Number"));
        assert!(svg_texts[1].contains("Client") && svg_texts[1].contains("Edge API") && svg_texts[1].contains("marker-end"));

        let flow = opened.presentation.flow.as_deref().expect("flow");
        let table_count = flow.body.iter().filter(|b| matches!(b, Block::Table(_))).count();
        assert_eq!(table_count, 5, "expected 5 native DOCX tables (state-table, proto, graphql, asyncapi, test-vectors)");

        let docx = opened
            .source
            .save(&opened.presentation, crate::SaveOptions::default())
            .expect("save protocol spec docx");
        assert!(docx.len() > 4_000);

        // 2. Verify state-table reachability linter catches OrphanState!
        let report = diagnose_markdown_specification(md, None, None);
        assert!(
            report.diagnostics.iter().any(|d| d.kind == "unreachable_state" && d.message.contains("OrphanState")),
            "expected unreachable_state diagnostic for OrphanState: {:?}",
            report.diagnostics
        );
    }

    #[test]
    fn markdown_classification_embeds_metadata_and_template_labels_in_docx_and_pptx() {
        // 1. Markdown -> DOCX auto classification header + custom.xml + roundtrip
        let md_doc = "\
---
title: 予算審議メモ
sensitivity: 社外秘
distribution_scope: 経営会議メンバー限定
distribution_purpose: 第3四半期予算審議用
handling_notice: 再配布禁止
---

# 概要

本文テキスト。
";
        let opened_doc = open_markdown(md_doc.as_bytes().to_vec()).unwrap();
        let flow = opened_doc.presentation.flow.as_deref().expect("flow");
        assert!(!flow.linked[0], "classification header should be populated");
        let header_text: String = flow
            .header
            .iter()
            .filter_map(|b| match b {
                Block::Paragraph(p) => Some(flow_paragraph_plain_text(p)),
                _ => None,
            })
            .collect();
        assert!(header_text.contains("[社外秘]"), "header={header_text}");
        assert!(header_text.contains("経営会議メンバー限定"), "header={header_text}");
        assert!(header_text.contains("第3四半期予算審議用"), "header={header_text}");

        let saved_docx = opened_doc
            .source
            .save(&opened_doc.presentation, crate::SaveOptions::default())
            .unwrap();
        let inspected_docx = crate::sensitivity::inspect_ooxml_sensitivity(&saved_docx)
            .unwrap()
            .expect("docx sensitivity metadata");
        assert_eq!(inspected_docx.level, crate::sensitivity::SensitivityLevel::Confidential);
        assert_eq!(inspected_docx.display_name, "社外秘");
        assert_eq!(inspected_docx.distribution_scope.as_deref(), Some("経営会議メンバー限定"));
        assert_eq!(inspected_docx.distribution_purpose.as_deref(), Some("第3四半期予算審議用"));
        assert_eq!(inspected_docx.handling_notice.as_deref(), Some("再配布禁止"));

        let roundtripped_md = export_docx_to_markdown(&saved_docx).unwrap();
        assert!(roundtripped_md.contains("sensitivity: 社外秘"), "md={roundtripped_md}");
        assert!(roundtripped_md.contains("distribution_scope: 経営会議メンバー限定"));
        assert!(roundtripped_md.contains("distribution_purpose: 第3四半期予算審議用"));

        // 2. Markdown -> DOCX explicit header template placeholder expansion
        let md_tpl = "\
---
sensitivity: 極秘
distribution_scope: 監査委員会
distribution_purpose: 内部監査
header: \"[{sensitivity}] {distribution_scope} / {distribution_purpose} - {page}\"
---

# 監査報告
";
        let opened_tpl = open_markdown(md_tpl.as_bytes().to_vec()).unwrap();
        let tpl_header: String = opened_tpl
            .presentation
            .flow
            .as_deref()
            .unwrap()
            .header
            .iter()
            .filter_map(|b| match b {
                Block::Paragraph(p) => Some(flow_paragraph_plain_text(p)),
                _ => None,
            })
            .collect();
        assert!(tpl_header.contains("[極秘] 監査委員会 / 内部監査"), "tpl_header={tpl_header}");

        // 3. Markdown -> PPTX pill badge (incl. cover) + footer + custom.xml + export roundtrip
        let md_deck = "\
---
marp: true
theme: corporate
sensitivity: 社外秘
distribution_scope: 経営会議メンバー限定
distribution_purpose: 第3四半期予算審議
---

# 第3四半期 業績報告

経営会議向けサマリー

---

# 主要KPI

- 売上高: 前年比 +18%
- 営業利益率: 22.4%
";
        let opened_deck = open_markdown_presentation(md_deck.as_bytes().to_vec()).unwrap();
        assert_eq!(opened_deck.presentation.slides.len(), 2);
        for (idx, slide) in opened_deck.presentation.slides.iter().enumerate() {
            assert!(
                slide
                    .shape_names
                    .values()
                    .any(|n| n == slide_layout::CLASSIFICATION_BADGE_SHAPE_NAME),
                "slide {} missing classification badge",
                idx + 1
            );
            assert!(
                slide
                    .shape_names
                    .values()
                    .any(|n| n == slide_layout::CLASSIFICATION_FOOTER_SHAPE_NAME),
                "slide {} missing classification footer",
                idx + 1
            );
        }

        let saved_pptx = opened_deck
            .source
            .save(&opened_deck.presentation, crate::SaveOptions::default())
            .unwrap();
        let inspected_pptx = crate::sensitivity::inspect_ooxml_sensitivity(&saved_pptx)
            .unwrap()
            .expect("pptx sensitivity metadata");
        assert_eq!(inspected_pptx.level, crate::sensitivity::SensitivityLevel::Confidential);
        assert_eq!(inspected_pptx.display_name, "社外秘");
        assert_eq!(inspected_pptx.distribution_scope.as_deref(), Some("経営会議メンバー限定"));
        assert_eq!(inspected_pptx.distribution_purpose.as_deref(), Some("第3四半期予算審議"));

        let exported_deck_md = export_presentation_markdown(&opened_deck.presentation);
        assert!(exported_deck_md.contains("sensitivity: 社外秘"));
        assert!(exported_deck_md.contains("distribution_scope: 経営会議メンバー限定"));
        assert!(exported_deck_md.contains("distribution_purpose: 第3四半期予算審議"));
    }

    #[test]
    fn markdown_classification_embeds_nco_tags_and_roundtrips() {
        let md_deck = "\
---
marp: true
classification_profile: nco-gov
classification_tags:
  - 機密性2
  - 完全性2
  - 複製禁止
distribution_scope: 情報システム課限り
owner: 情報システム課
contact: 内線 1234
---

# システム整備計画

概要スライド
";
        let opened_deck = open_markdown_presentation(md_deck.as_bytes().to_vec()).unwrap();
        let saved_pptx = opened_deck
            .source
            .save(&opened_deck.presentation, crate::SaveOptions::default())
            .unwrap();
        let inspected = crate::sensitivity::inspect_ooxml_sensitivity(&saved_pptx)
            .unwrap()
            .expect("nco pptx metadata");
        assert_eq!(inspected.profile.as_deref(), Some("nco-gov"));
        assert_eq!(inspected.display_name, "機密性2");
        assert_eq!(inspected.level, crate::sensitivity::SensitivityLevel::Confidential);
        assert_eq!(inspected.tags, vec!["機密性2", "完全性2", "複製禁止"]);
        assert_eq!(inspected.contact.as_deref(), Some("内線 1234"));
        let pol = inspected.effective_policy.as_ref().expect("policy");
        assert!(pol.block_external_ai);
        assert!(pol.require_encryption);
        assert!(pol.recommend_signature);

        let slide = &opened_deck.presentation.slides[0];
        let footer_id = slide
            .shape_names
            .iter()
            .find(|(_, name)| name.as_str() == slide_layout::CLASSIFICATION_FOOTER_SHAPE_NAME)
            .map(|(id, _)| *id)
            .expect("footer shape");
        let footer_text: String = slide
            .shapes
            .iter()
            .find(|s| s.id == footer_id)
            .and_then(|s| s.text_body())
            .map(|tb| {
                tb.paragraphs
                    .iter()
                    .flat_map(|p| p.runs.iter().map(|r| r.text.as_str()))
                    .collect()
            })
            .unwrap_or_default();
        assert!(footer_text.contains("[完全性2] [複製禁止]"), "footer={footer_text}");
        assert!(footer_text.contains("情報システム課"), "footer={footer_text}");

        let exported_md = export_presentation_markdown(&opened_deck.presentation);
        assert!(exported_md.contains("classification_profile: nco-gov"), "md={exported_md}");
        assert!(
            exported_md.contains("classification_tags: [機密性2, 完全性2, 複製禁止]"),
            "md={exported_md}"
        );
        assert!(exported_md.contains("classification_contact: 内線 1234"), "md={exported_md}");

        // DOCX path with NCO tags
        let opened_doc = open_markdown(md_deck.as_bytes().to_vec()).unwrap();
        let saved_docx = opened_doc
            .source
            .save(&opened_doc.presentation, crate::SaveOptions::default())
            .unwrap();
        let doc_md = export_docx_to_markdown(&saved_docx).unwrap();
        assert!(doc_md.contains("classification_profile: nco-gov"), "doc_md={doc_md}");
        assert!(
            doc_md.contains("classification_tags: [機密性2, 完全性2, 複製禁止]")
                || (doc_md.contains("classification_tags:")
                    && doc_md.contains("- 機密性2")
                    && doc_md.contains("- 完全性2")
                    && doc_md.contains("- 複製禁止")),
            "doc_md={doc_md}"
        );
    }

    #[test]
    fn markdown_auto_preprocess_dialects_academic_and_reproducible_end_to_end() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("sales.csv"),
            "dept,amount\nDX,120\nDX,180\nSRE,90\n",
        )
        .unwrap();

        let src = concat!(
            "---\n",
            "title: 統合自動プレプロセス検証\n",
            "manual_profile: student\n",
            "citation_style: sist02\n",
            "---\n\n",
            "# 第1章 はじめに\n\n",
            "保存は <kbd>Ctrl</kbd>+<kbd>S</kbd> です。[@knuth1984] と @fig:arch を参照。\n\n",
            "システム構成図 {#fig:arch}\n\n",
            ":::message alert\n",
            "本番データに直接接続しないでください。\n",
            ":::\n\n",
            ":::answer\n",
            "秘密の模範解答\n",
            ":::\n\n",
            ":::instructor-only\n",
            "講師用の時間配分メモ\n",
            ":::\n\n",
            "```bibtex\n",
            "@article{knuth1984,\n",
            "  author = {Knuth, Donald E.},\n",
            "  title = {Literate Programming},\n",
            "  journal = {Comput. J.},\n",
            "  year = {1984}\n",
            "}\n",
            "```\n\n",
            "```sql source=\"./sales.csv\" render=\"table\" title=\"部門別売上\"\n",
            "SELECT dept, SUM(amount) AS total FROM sales GROUP BY dept ORDER BY total DESC\n",
            "```\n",
        );

        let opened = open_markdown_with_base_dir(src.as_bytes().to_vec(), Some(dir.path()))
            .expect("open_markdown_with_base_dir succeeds");
        let flow = opened.presentation.flow.as_deref().expect("flow");
        let mut all_text = String::new();
        for b in &flow.body {
            match b {
                Block::Paragraph(p) => {
                    all_text.push_str(&p.text());
                    all_text.push('\n');
                }
                Block::Table(t) => {
                    for row in &t.rows {
                        for cell in &row.cells {
                            for block in &cell.blocks {
                                if let Block::Paragraph(p) = block {
                                    all_text.push_str(&p.text());
                                    all_text.push(' ');
                                }
                            }
                        }
                        all_text.push('\n');
                    }
                }
            }
        }

        assert!(all_text.contains("[Ctrl]+[S]"), "expected kbd keycaps: {all_text}");
        assert!(all_text.contains("図1"), "expected Quarto crossref 図1: {all_text}");
        assert!(all_text.contains("1)"), "expected SIST 02 citation 1): {all_text}");
        assert!(all_text.contains("参考文献"), "expected auto-generated bibliography: {all_text}");
        assert!(all_text.contains("[ 解答欄 ]"), "expected student masked answer: {all_text}");
        assert!(!all_text.contains("秘密の模範解答"), "answer must be hidden in student profile");
        assert!(!all_text.contains("講師用の時間配分メモ"), "instructor-only must be stripped");
        assert!(all_text.contains("300"), "expected SQL aggregated total 300: {all_text}");

        let docx = opened
            .source
            .save(&opened.presentation, crate::SaveOptions::default())
            .expect("save auto-preprocessed DOCX");
        assert!(docx.len() > 4_000, "saved docx unexpectedly small");

        // Regression check: MyST `:::{warning}` must still work natively without collision
        let myst_src = ":::{warning}\nMyST warning body.\n:::\n";
        let opened_myst = open_markdown(myst_src.as_bytes().to_vec()).unwrap();
        let exported_myst = export_docx_to_markdown(
            &opened_myst
                .source
                .save(&opened_myst.presentation, crate::SaveOptions::default())
                .unwrap(),
        )
        .unwrap();
        assert!(exported_myst.contains("> [!WARNING]"), "exported_myst={exported_myst}");
    }

    #[test]
    fn security_markdown_tlp_and_findings_end_to_end() {
        let md = "\
---
title: 脆弱性診断報告書
tlp: AMBER+STRICT
---

# サマリー

:::finding-summary

# 詳細

:::finding
id: SEC-001
title: SSRF in Webhook Endpoint
cvss: CVSS:3.1/AV:N/AC:L/PR:L/UI:N/S:C/C:H/I:L/A:N
cwe: CWE-918
status: open
affected: /api/webhooks/test
remediation: Allowlist outbound hosts and block link-local metadata IPs.
:::

:::ioc
- URL | hxxps://169.254.169[.]254/latest/meta-data/ | Metadata probe
:::

:::timeline
- 2026-12-01T12:00:00Z | Discovery | Reproduced SSRF
- 2026-12-01T09:00:00Z | Recon | Identified webhook endpoint
:::
";
        let opened = open_markdown(md.as_bytes().to_vec()).expect("open security markdown");
        let flow = opened.presentation.flow.as_deref().expect("flow");
        let header_text: String = flow
            .header
            .iter()
            .filter_map(|b| match b {
                Block::Paragraph(p) => Some(flow_paragraph_plain_text(p)),
                _ => None,
            })
            .collect();
        assert!(
            header_text.contains("TLP:AMBER+STRICT"),
            "expected TLP:AMBER+STRICT header banner, got: {header_text}"
        );

        let mut body_text = String::new();
        for b in &flow.body {
            if let Block::Table(t) = b {
                for row in &t.rows {
                    for cell in &row.cells {
                        for cb in &cell.blocks {
                            if let Block::Paragraph(p) = cb {
                                body_text.push_str(&flow_paragraph_plain_text(p));
                                body_text.push(' ');
                            }
                        }
                    }
                    body_text.push('\n');
                }
            }
        }
        assert!(body_text.contains("SEC-001"), "expected SEC-001: {body_text}");
        assert!(body_text.contains("8.5"), "expected CVSS 8.5: {body_text}");
        assert!(body_text.contains("[HIGH]"), "expected [HIGH] badge: {body_text}");
        assert!(
            body_text.contains("hxxps://169.254.169[.]254/latest/meta-data/"),
            "expected defanged IOC: {body_text}"
        );

        let docx = opened
            .source
            .save(&opened.presentation, crate::SaveOptions::default())
            .expect("save DOCX");
        let inspected = crate::sensitivity::inspect_ooxml_sensitivity(&docx)
            .unwrap()
            .expect("tlp metadata in docx");
        assert!(
            inspected.tags.iter().any(|t| t == "TLP:AMBER+STRICT"),
            "tags={:?}",
            inspected.tags
        );
    }

    #[test]
    fn slide_auto_layout_dads_phase1_chrome_sidebar_agenda_and_backcover() {
        let result = std::thread::Builder::new()
            .stack_size(8 * 1024 * 1024)
            .spawn(check_dads_phase1_chrome_sidebar_agenda_and_backcover)
            .expect("spawn dads phase1 test thread")
            .join();
        if let Err(panic) = result {
            std::panic::resume_unwind(panic);
        }
    }

    fn check_dads_phase1_chrome_sidebar_agenda_and_backcover() {
        let md = r#"---
marp: true
theme: dads
paginate: true
organization: "デジタル庁（サンプル）"
presenter: "登壇者 太郎"
date: "2026年8月1日"
event: "サンプルフォーラム"
footer: "© Sample Organization"
---

# 安心・便利で強靱なデジタル社会

～AX／DXによる社会変革の実現～

---

<!-- _kicker: Agenda -->

# 本日のながれ

<!-- _agenda: 1 -->

---

# 第1章　国の基盤強化と課題

---

<!-- _sidebar: "カテゴリA\n施策テーマ" -->

# 政府自らが生成AIを先導的に利活用する

> ガバメントAIの実現に向けた取組として、職員がセキュアに利用できる基盤を整備します。

### これまでの主な取組
- 大規模実証事業を展開
- ガイドラインの整備

### 今後の主な取組
- 全機関への段階的展開
- 活用事例の横展開

---

<!-- _layout: backcover -->

# デジタル庁（サンプル）

お問い合わせは公式サイトまで
"#;
        let pptx = import_markdown_to_pptx_bytes(md.as_bytes()).expect("convert dads phase1 deck");
        let deck = crate::read(&pptx).expect("read dads phase1 pptx");
        assert_eq!(deck.slides.len(), 5);

        let slide_text = |idx: usize| -> String {
            deck.slides[idx]
                .shapes
                .iter()
                .filter_map(|s| s.text_body())
                .map(|b| b.text())
                .collect::<Vec<_>>()
                .join(" ")
        };

        // Slide 1: SplitBand cover (left primary panel at x=0, white title, presenter, date/event, org, footer suppressed)
        let s1 = &deck.slides[0];
        let has_split_panel = s1.shapes.iter().any(|sh| {
            matches!(
                &sh.kind,
                ShapeKind::Auto(a)
                    if a.text.is_none()
                        && sh.frame.x == 0
                        && sh.frame.y == 0
                        && sh.frame.height == deck.slide_size.height
                        && matches!(&a.fill, Fill::Solid(c) if c.rgb == Rgb(0x0017C1))
            )
        });
        assert!(has_split_panel, "expected DADS SplitBand left primary panel on cover");
        let s1_txt = slide_text(0);
        assert!(
            s1_txt.contains("登壇者 太郎")
                && s1_txt.contains("2026年8月1日")
                && s1_txt.contains("サンプルフォーラム")
                && s1_txt.contains("デジタル庁（サンプル）"),
            "missing cover metadata in s1={s1_txt}"
        );
        assert!(!s1_txt.contains("© Sample Organization"), "cover should suppress footer: {s1_txt}");

        // Slide 2: DADS circular agenda + kicker + top-right organization + editorial stripe
        let s2 = &deck.slides[1];
        let ellipse_nums: Vec<String> = s2
            .shapes
            .iter()
            .filter_map(|sh| match &sh.kind {
                ShapeKind::Auto(a) if matches!(a.geometry, ibis_doc_model::Geometry::Ellipse) => {
                    a.text.as_ref().map(|t| t.text().trim().to_string())
                }
                _ => None,
            })
            .collect();
        assert!(
            ellipse_nums.contains(&"1".to_string()),
            "expected DADS circular agenda badge '1': {ellipse_nums:?}"
        );
        let s2_txt = slide_text(1);
        assert!(
            s2_txt.contains("Agenda") && s2_txt.contains("デジタル庁（サンプル）"),
            "expected kicker and organization on slide 2: {s2_txt}"
        );

        // Slide 3: WarmBand section divider (#F3EEE5)
        let s3 = &deck.slides[2];
        assert!(
            matches!(s3.background, Fill::Solid(c) if c.rgb == Rgb(0xF3EEE5)),
            "expected WarmBand #F3EEE5 background on section divider, got {:?}",
            s3.background
        );

        // Slide 4: Full-height _sidebar + lead summary bar + body cards + shifted footer
        let s4 = &deck.slides[3];
        let sb_shape = s4
            .shapes
            .iter()
            .find(|sh| {
                sh.frame.x == 0
                    && sh.frame.y == 0
                    && sh.frame.height == deck.slide_size.height
                    && sh.text_body().is_some_and(|b| b.text().contains("カテゴリA"))
            })
            .expect("expected full-height left _sidebar shape");
        let sb_right = sb_shape.frame.x + sb_shape.frame.width;
        let has_shifted_content = s4
            .shapes
            .iter()
            .filter(|sh| sh.id != sb_shape.id && sh.text_body().is_some())
            .all(|sh| sh.frame.x >= sb_right);
        assert!(has_shifted_content, "all text shapes must sit cleanly right of _sidebar");
        let s4_txt = slide_text(3);
        assert!(
            s4_txt.contains("ガバメントAIの実現に向けた取組として")
                && s4_txt.contains("© Sample Organization"),
            "expected lead summary bar and shifted footer in s4={s4_txt}"
        );

        // Slide 5: Backcover with bottom gradient
        let s5 = &deck.slides[4];
        let has_bottom_gradient = s5.shapes.iter().any(|sh| {
            matches!(
                &sh.kind,
                ShapeKind::Auto(a)
                    if a.text.is_none()
                        && matches!(&a.fill, Fill::Linear { .. })
                        && sh.frame.y + sh.frame.height == deck.slide_size.height
            )
        });
        assert!(has_bottom_gradient, "expected bottom linear gradient band on backcover");

        for (idx, slide) in deck.slides.iter().enumerate() {
            let diags = slide_layout::diagnose_slide_layout_with_size(slide, idx, deck.slide_size);
            let geom_issues: Vec<_> = diags
                .iter()
                .filter(|d| matches!(d.kind, "out_of_bounds" | "shape_overlap" | "text_overflow"))
                .collect();
            assert!(
                geom_issues.is_empty(),
                "DADS phase1 slide {} has geometric layout issues: {:?}",
                idx + 1,
                geom_issues
            );
        }

        // Generic theme (`carbon`) also supports `_sidebar` cleanly with zero overlap
        let carbon_md = r#"---
marp: true
theme: carbon
footer: "Carbon Deck"
---

# Overview

Subtitle line

---

<!-- _sidebar: "Platform\nReliability" -->

# Architecture Summary

> Multi-region active-active failover across three zones.

### Compute
- Edge workers

### Storage
- Replicated SQL
"#;
        let carbon_pptx =
            import_markdown_to_pptx_bytes(carbon_md.as_bytes()).expect("convert carbon sidebar deck");
        let carbon_deck = crate::read(&carbon_pptx).expect("read carbon pptx");
        assert_eq!(carbon_deck.slides.len(), 2);
        let c_s2 = &carbon_deck.slides[1];
        assert!(
            c_s2.shapes.iter().any(|sh| {
                sh.frame.x == 0
                    && sh.frame.height == carbon_deck.slide_size.height
                    && sh.text_body().is_some_and(|b| b.text().contains("Platform"))
            }),
            "expected theme-agnostic _sidebar on carbon slide"
        );
        for (idx, slide) in carbon_deck.slides.iter().enumerate() {
            let diags = slide_layout::diagnose_slide_layout_with_size(
                slide,
                idx,
                carbon_deck.slide_size,
            );
            let geom_issues: Vec<_> = diags
                .iter()
                .filter(|d| matches!(d.kind, "out_of_bounds" | "shape_overlap" | "text_overflow"))
                .collect();
            assert!(
                geom_issues.is_empty(),
                "carbon sidebar slide {} has geometric issues: {:?}",
                idx + 1,
                geom_issues
            );
        }
    }

    #[test]
    fn slide_auto_layout_dads_phase2_policy_brief_point_rows_profile_mvv_quote_and_clauses() {
        let result = std::thread::Builder::new()
            .stack_size(8 * 1024 * 1024)
            .spawn(check_dads_phase2_layouts)
            .expect("spawn dads phase2 test thread")
            .join();
        if let Err(panic) = result {
            std::panic::resume_unwind(panic);
        }
    }

    fn check_dads_phase2_layouts() {
        const TINY_PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
        let md = r#"---
marp: true
theme: dads
paginate: true
organization: "デジタル庁（サンプル）"
presenter: "山田 花子"
footer: "© Sample Agency"
---

# 安心・便利なデジタル社会

Phase 2 レイアウト実証デッキ

---

<!-- _kicker: Agenda -->

# 本日のながれ

<!-- _agenda: 1 -->

---

<!-- _layout: profile -->
<!-- _kicker: Profile -->

# 自己紹介

![portrait](data:image/png;base64,{TINY_PNG_B64})

## {山田|やまだ} {花子|はなこ}

デジタル推進担当

### 兼務 ｜ Concurrent Positions
- 行政改革担当
- 制度見直し担当
- サイバー安全保障担当
- 人材育成担当

---

<!-- _layout: mvv -->

# 理念と価値観

## ミッション
誰一人取り残されないデジタル化を

一人ひとりの多様な幸せを実現するデジタル社会を目指します。

## ビジョン
- 優しいサービスのつくり手へ
- 大胆に革新していく行政へ

## バリュー
- 一人ひとりのために
- 常に目的を問い

---

<!-- _layout: point-rows -->

# これまでの主な取組

### 国のクラウド基盤整備
- 共通クラウド基盤を整備し **12府省庁** が利用開始
- 監視体制の強化により重大インシデントを抑制
※ 運用実績は令和8年時点の集計

![図1: クラウド構成イメージ](data:image/png;base64,{TINY_PNG_B64})

### 自治体システムの標準化
- **70%以上** の団体が標準準拠システムへ移行
- 窓口手続の簡素化モデルを全国展開

![図2: 窓口改革イメージ](data:image/png;base64,{TINY_PNG_B64})

---

<!-- _sidebar: "政府における\nAX／DX推進\n基盤の高度化" -->

# 政府自らが生成AIを先導的に利活用する

> ガバメントAIの実現に向けた取組として、職員がセキュアに利用できる共通環境を整備します。

### これまでの主な取組
- 大規模実証事業により **10.5万人** が利用可能
- 約 **30個** のAIアプリを開発・提供

### 今後の主な取組
- 全府省庁の **約18万人** へ段階的展開
- 公開を通じて自治体での活用を支援

```arch
direction: lr
zones:
  - id: gov
    label: 政府利用環境
    nodes:
      - { id: user, label: 政府職員, icon: browser }
      - { id: app, label: 生成AI基盤, icon: api }
edges:
  - from: user
    to: app
```

---

<!-- _layout: quote-case -->

# 創設の背景と事例

![創設時](data:image/png;base64,{TINY_PNG_B64})

> 思い切ってデジタル化を進めなければ、日本を変えることはできない。強力にリードする司令塔が必要である。 — 2021年 設立挨拶要旨

### 制度見直しの事例
- 書面・対面を前提とする規制を見直し、オンライン実施を拡大。

### 現場業務の効率化
- 自治体窓口における手続時間と書類確認負担を大幅に削減。

---

<!-- _layout: policy-clauses -->

# データ利活用に向けた制度整備

## デジタル行政推進法等改正法

### 1 認定制度の創設
国の保有データの活用を通じた重点分野と安全管理指針を策定。

### 2 データの共同整備
官民が共同で整備する公的基礎情報データベースの計画を規定。

## 個人情報保護法等改正法

### 1 適正なデータ利活用
統計作成等のみに利用される場合の同意要件を整理。

### 2 リスク対応の規律
未成年者の個人情報や生体データに関する規律を明確化。

---

<!-- _layout: policy-clauses -->

# 自動運転の社会実装に向けた課題と施策

## 開発環境の整備

### 主な課題（ボトルネック）
- 開発に必要な計算基盤・学習データの不足

### 講じるべき施策
- 計算基盤整備とデータエコシステムの構築を支援

## 導入環境の整備

### 主な課題（ボトルネック）
- 安全基準の明確化と通信環境の確保

### 講じるべき施策
- 優良認定制度の創設と通信インフラ整備を推進

---

<!-- _layout: backcover -->

# お問い合わせ（裏表紙）

Digital Agency Sample
"#
        .replace("{TINY_PNG_B64}", TINY_PNG_B64);

        let pptx = import_markdown_to_pptx_bytes(md.as_bytes()).expect("convert dads phase2 deck");
        let deck = crate::read(&pptx).expect("read dads phase2 pptx");
        assert_eq!(deck.slides.len(), 10);

        let slide_text = |idx: usize| -> String {
            deck.slides[idx]
                .shapes
                .iter()
                .filter_map(|s| s.text_body())
                .map(|b| b.text())
                .collect::<Vec<_>>()
                .join(" ")
        };

        // Slide 2: Agenda should exclude backcover
        let s2_txt = slide_text(1);
        assert!(!s2_txt.contains("お問い合わせ（裏表紙）"), "agenda must exclude backcover: {s2_txt}");

        // Slide 3: Profile has portrait, separated ruby reading, and 4 position pills
        let s3 = &deck.slides[2];
        assert!(s3.shapes.iter().any(|sh| matches!(sh.kind, ShapeKind::Picture(_))));
        let s3_txt = slide_text(2);
        assert!(
            s3_txt.contains("山田 花子")
                && s3_txt.contains("やまだ はなこ")
                && s3_txt.contains("行政改革担当")
                && s3_txt.contains("人材育成担当"),
            "missing profile fields: {s3_txt}"
        );

        // Slide 4: MVV has Mission + Vision + Values
        let s4_txt = slide_text(3);
        assert!(
            s4_txt.contains("誰一人取り残されないデジタル化を")
                && s4_txt.contains("優しいサービスのつくり手へ")
                && s4_txt.contains("常に目的を問い"),
            "missing mvv content: {s4_txt}"
        );

        // Slide 5: Point-rows has ✓ bullets, ※ footnote, ▲ caption, and highlighted metric
        let s5_txt = slide_text(4);
        assert!(
            s5_txt.contains("✓") && s5_txt.contains("※") && s5_txt.contains("▲ 図1: クラウド構成イメージ"),
            "missing point-rows markers: {s5_txt}"
        );

        // Slide 6: Auto-detected policy-brief on _sidebar + right arch diagram + primary-colored KPI run
        let s6 = &deck.slides[5];
        let has_solid_future_band = s6.shapes.iter().any(|sh| {
            matches!(
                &sh.kind,
                ShapeKind::Auto(a)
                    if a.text.as_ref().is_some_and(|t| t.text().contains("今後の主な取組"))
                        && matches!(&a.fill, Fill::Solid(c) if c.rgb == Rgb(0x0017C1))
            )
        });
        assert!(has_solid_future_band, "expected solid primary future header in policy-brief");
        let has_highlighted_kpi_run = s6.shapes.iter().any(|sh| {
            sh.text_body().is_some_and(|tb| {
                tb.paragraphs.iter().any(|p| {
                    let kpi_text: String = p
                        .runs
                        .iter()
                        .filter(|r| r.style.color == Some(Rgb(0x0017C1)))
                        .map(|r| r.text.as_str())
                        .collect();
                    kpi_text.contains("10.5") && kpi_text.contains("万人")
                })
            })
        });
        assert!(has_highlighted_kpi_run, "expected primary-highlighted inline numeric KPI '10.5万人'");

        // Slide 7: Quote-case has oversized “ glyph, attribution, and 2 bottom reference cards
        let s7_txt = slide_text(6);
        assert!(
            s7_txt.contains("“") && s7_txt.contains("2021年 設立挨拶要旨") && s7_txt.contains("制度見直しの事例"),
            "missing quote-case elements: {s7_txt}"
        );

        // Slide 8: Policy-clauses Mode A has 2 solid-primary header bars
        let s8 = &deck.slides[7];
        let solid_hdr_count = s8
            .shapes
            .iter()
            .filter(|sh| {
                matches!(
                    &sh.kind,
                    ShapeKind::Auto(a)
                        if a.text.is_some()
                            && matches!(&a.fill, Fill::Solid(c) if c.rgb == Rgb(0x0017C1))
                )
            })
            .count();
        assert!(solid_hdr_count >= 2, "expected 2 solid primary column headers in policy-clauses Mode A");

        // Slide 9: Policy-clauses Mode B has rightArrow connectors
        let s9 = &deck.slides[8];
        let has_arrows = s9.shapes.iter().any(|sh| {
            matches!(&sh.kind, ShapeKind::Auto(a) if a.text.is_none() && a.geometry.preset_name() == Some("rightArrow"))
        });
        assert!(has_arrows, "expected arrow connectors in policy-clauses Mode B");

        for (idx, slide) in deck.slides.iter().enumerate() {
            let diags = slide_layout::diagnose_slide_layout_with_size(slide, idx, deck.slide_size);
            let geom_issues: Vec<_> = diags
                .iter()
                .filter(|d| matches!(d.kind, "out_of_bounds" | "shape_overlap" | "text_overflow"))
                .collect();
            assert!(
                geom_issues.is_empty(),
                "DADS phase2 slide {} has geometric layout issues: {:?}",
                idx + 1,
                geom_issues
            );
        }
    }

    #[test]
    fn slide_auto_layout_dads_phase3_native_charts_combo_badges_and_kpi_dashboard() {
        let result = std::thread::Builder::new()
            .stack_size(8 * 1024 * 1024)
            .spawn(check_dads_phase3_charts_and_dashboard)
            .expect("spawn dads phase3 test thread")
            .join();
        if let Err(panic) = result {
            std::panic::resume_unwind(panic);
        }
    }

    fn check_dads_phase3_charts_and_dashboard() {
        let md = r##"---
marp: true
theme: dads
paginate: true
organization: "デジタル庁（サンプル）"
footer: "© Sample Agency"
---

# データ可視化と調査ダッシュボード

Phase 3 拡張チャート実証

---

# 申請件数の内訳推移（積み上げ縦棒＋傾向バッジ）

```chart
type: stacked-column
title: オンライン申請件数推移
unit: "（単位：千件）"
badge: "4年連続増加（+42%）"
trend: up
note: "※ 令和8年度調査集計値"
data_labels: true
categories: [R4, R5, R6, R7]
series:
  - name: 国税
    values: [120, 145, 170, 210]
  - name: 地方税
    values: [80, 95, 115, 140]
  - name: 社会保険
    values: [60, 75, 92, 118]
  - name: その他手続
    values: [40, 48, 55, 72]
```

---

# 構成比の推移（100%積み上げ横棒＋配色）

```chart
type: percent-stacked-bar
title: チャネル別比率
colors: ["#0017C1", "#638BF0", "#C5D7FB"]
legend: top
data_labels: true
categories: [R5, R6, R7]
series:
  - name: オンライン
    values: [45, 62, 78]
  - name: 郵便・郵送
    values: [30, 22, 13]
  - name: 窓口対面
    values: [25, 16, 9]
```

---

# 予算執行額と達成率の推移（2軸複合チャート）

```chart
type: combo-secondary
title: 執行額と達成率
y_range: [0, 200]
y2_range: [0, 100]
data_labels: true
categories: [R4, R5, R6, R7]
series:
  - name: 当初予算（億円）
    type: bar
    values: [100, 120, 140, 160]
  - name: 執行実績（億円）
    type: bar
    values: [82, 108, 128, 152]
  - name: 達成率（%）
    type: line
    axis: secondary
    values: [82, 90, 91, 95]
```

---

<!-- _chart: stacked-column labels "表からの積み上げ" -->

# 表記法からの積み上げ変換

| 年度 | 基盤整備 | 利用支援 |
| --- | ---: | ---: |
| R5 | 30 | 20 |
| R6 | 45 | 35 |
| R7 | 60 | 50 |

---

<!-- _layout: kpi-charts -->

# 利用者満足度調査サマリー

### ① 総合満足度
**85.2%**
前年比 +4.8pt

```chart
type: column
legend: none
data_labels: true
categories: [R5, R6, R7]
series:
  - name: 満足度
    values: [76, 80, 85]
```
※ 回答数 n=2,400

### ② 申請完了率
**91.4%**
前年比 +6.1pt

```chart
type: column
legend: none
data_labels: true
categories: [R5, R6, R7]
series:
  - name: 完了率
    values: [81, 85, 91]
```
※ ログ計測値

### ③ 継続意向
**88.0%**
高評価維持

```chart
type: column
legend: none
data_labels: true
categories: [R5, R6, R7]
series:
  - name: 継続
    values: [82, 86, 88]
```
※ 利用者アンケート

### ④ 問い合わせ削減
**▲34%**
チャット導入効果

```chart
type: line
legend: none
data_labels: true
categories: [R5, R6, R7]
series:
  - name: 比率
    values: [100, 79, 66]
```
※ R5基準=100

### ⑤ モバイル比率
**74.5%**
前年比 +9.2pt

```chart
type: pie
legend: none
data_labels: true
categories: [携帯, PC]
series:
  - name: 比率
    values: [75, 25]
```
※ アクセス解析
"##;

        let pptx = import_markdown_to_pptx_bytes(md.as_bytes()).expect("convert dads phase3 deck");
        let deck = crate::read(&pptx).expect("read dads phase3 pptx");
        assert_eq!(deck.slides.len(), 6);

        let slide_text = |idx: usize| -> String {
            deck.slides[idx]
                .shapes
                .iter()
                .filter_map(|s| s.text_body())
                .map(|b| b.text())
                .collect::<Vec<_>>()
                .join(" ")
        };

        // Slide 2: Stacked column (4 series), Center data labels on all 4, upArrow, badge & note
        let s2 = &deck.slides[1];
        let s2_chart = s2
            .shapes
            .iter()
            .find_map(|sh| match &sh.kind {
                ShapeKind::Chart(c) => Some(c.as_ref()),
                _ => None,
            })
            .expect("slide 2 chart");
        assert_eq!(s2_chart.groups.len(), 1);
        assert_eq!(s2_chart.groups[0].grouping, ibis_doc_model::Grouping::Stacked);
        assert_eq!(s2_chart.groups[0].series.len(), 4);
        assert!(
            s2_chart.groups[0].series.iter().all(|s| {
                s.labels.as_ref().is_some_and(|l| {
                    l.show_value && l.position == Some(ibis_doc_model::LabelPosition::Center)
                })
            }),
            "expected Center value data labels on all 4 stacked series"
        );
        assert!(
            s2.shapes.iter().any(|sh| matches!(
                &sh.kind,
                ShapeKind::Auto(a) if a.text.is_none() && a.geometry.preset_name() == Some("upArrow")
            )),
            "expected upArrow shape on chart overlay"
        );
        let s2_txt = slide_text(1);
        assert!(
            s2_txt.contains("4年連続増加（+42%）")
                && s2_txt.contains("（単位：千件）")
                && s2_txt.contains("※ 令和8年度調査集計値"),
            "missing chart overlay annotations: {s2_txt}"
        );

        // Slide 3: 100% stacked horizontal bar + custom RGB palette + top legend
        let s3_chart = deck.slides[2]
            .shapes
            .iter()
            .find_map(|sh| match &sh.kind {
                ShapeKind::Chart(c) => Some(c.as_ref()),
                _ => None,
            })
            .expect("slide 3 chart");
        assert_eq!(s3_chart.groups[0].grouping, ibis_doc_model::Grouping::PercentStacked);
        assert!(matches!(
            s3_chart.groups[0].kind,
            ibis_doc_model::ChartType::Bar { horizontal: true, .. }
        ));
        assert_eq!(
            s3_chart.legend.as_ref().and_then(|l| l.source_position),
            Some(ibis_doc_model::chart::LegendPosition::Top)
        );
        assert_eq!(
            s3_chart.groups[0].series[0].fill,
            Fill::Solid(ibis_doc_model::Color::opaque(Rgb(0x0017C1)))
        );
        assert_eq!(
            s3_chart.groups[0].series[1].fill,
            Fill::Solid(ibis_doc_model::Color::opaque(Rgb(0x638BF0)))
        );

        // Slide 4: 2-axis combo (2 bars + 1 line on secondary axis with custom y/y2 ranges + labels)
        let s4_chart = deck.slides[3]
            .shapes
            .iter()
            .find_map(|sh| match &sh.kind {
                ShapeKind::Chart(c) => Some(c.as_ref()),
                _ => None,
            })
            .expect("slide 4 combo chart");
        assert_eq!(s4_chart.groups.len(), 2);
        assert!(matches!(
            s4_chart.groups[0].kind,
            ibis_doc_model::ChartType::Bar { horizontal: false, .. }
        ));
        assert_eq!(s4_chart.groups[0].series.len(), 2);
        assert!(matches!(s4_chart.groups[1].kind, ibis_doc_model::ChartType::Line));
        assert_eq!(s4_chart.groups[1].series.len(), 1);
        let val_axes: Vec<_> = s4_chart
            .axes
            .iter()
            .filter(|a| a.kind == ibis_doc_model::chart::AxisKind::Value)
            .collect();
        assert_eq!(val_axes.len(), 2, "expected 2 value axes in combo-secondary");
        assert_eq!(val_axes[0].max, Some(ibis_doc_model::Number(200.0)));
        assert_eq!(val_axes[1].max, Some(ibis_doc_model::Number(100.0)));
        assert!(
            s4_chart.groups[0].series.iter().all(|s| s.labels.as_ref().is_some_and(|l| l.show_value))
                && s4_chart.groups[1].series[0].labels.as_ref().is_some_and(|l| l.show_value),
            "expected data labels on combo bar and line groups"
        );

        // Slide 5: table-to-chart stacked-column with labels
        let s5_chart = deck.slides[4]
            .shapes
            .iter()
            .find_map(|sh| match &sh.kind {
                ShapeKind::Chart(c) => Some(c.as_ref()),
                _ => None,
            })
            .expect("slide 5 table-to-chart");
        assert_eq!(s5_chart.groups[0].grouping, ibis_doc_model::Grouping::Stacked);
        assert!(
            s5_chart.groups[0].series.iter().all(|s| s.labels.as_ref().is_some_and(|l| l.show_value)),
            "expected data labels on _chart stacked-column"
        );

        // Slide 6: 5-column kpi-charts dashboard
        let s6 = &deck.slides[5];
        let s6_charts: Vec<_> = s6
            .shapes
            .iter()
            .filter_map(|sh| match &sh.kind {
                ShapeKind::Chart(c) => Some(c.as_ref()),
                _ => None,
            })
            .collect();
        assert_eq!(s6_charts.len(), 5, "expected 5 charts in 5-col kpi-charts dashboard");
        assert!(
            s6_charts.iter().all(|c| c.legend.is_none()),
            "expected legend: none respected across kpi-charts"
        );
        let s6_txt = slide_text(5);
        assert!(
            s6_txt.contains("85.2%") && s6_txt.contains("91.4%") && s6_txt.contains("74.5%"),
            "missing kpi-charts hero numbers: {s6_txt}"
        );

        for (idx, slide) in deck.slides.iter().enumerate() {
            let diags = slide_layout::diagnose_slide_layout_with_size(slide, idx, deck.slide_size);
            let geom_issues: Vec<_> = diags
                .iter()
                .filter(|d| matches!(d.kind, "out_of_bounds" | "shape_overlap" | "text_overflow"))
                .collect();
            assert!(
                geom_issues.is_empty(),
                "DADS phase3 slide {} has geometric layout issues: {:?}",
                idx + 1,
                geom_issues
            );
        }
    }

    #[test]
    fn slide_auto_layout_dads_phase4_composite_policy_sheet_era_timeline_annotated_image_and_gov_icons() {
        let result = std::thread::Builder::new()
            .stack_size(8 * 1024 * 1024)
            .spawn(check_dads_phase4_composite_visuals)
            .expect("spawn dads phase4 test thread")
            .join();
        if let Err(panic) = result {
            std::panic::resume_unwind(panic);
        }
    }

    fn check_dads_phase4_composite_visuals() {
        const TINY_PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
        let md = r##"---
marp: true
theme: dads
paginate: true
organization: "デジタル庁（サンプル）"
footer: "© Sample Agency"
---

# 複合政策シート・ロードマップ・注釈図版

Phase 4 検証デッキ

---

# 全体構成と業務改革（複合 policy-sheet）

```policy-sheet
legend_frame: "全体アーキテクチャ・改革概要"
rows:
  - height_ratio: 1.0
    arrow_between: true
    arrow_label: "連携"
    cols:
      - width_ratio: 2.2
        title: "処理フロー"
        kind: chevron-flow
        icon: gov:agency
        items: ["1. オンライン申請", "2. 自動審査", "3. 結果通知"]
      - width_ratio: 1.2
        title: "課題（ボトルネック）"
        style: bottleneck
        icon: gov:alert
        items: ["自治体ごとの独自様式が残存"]
  - height_ratio: 2.2
    cols:
      - title: "手続のBefore / After"
        compare:
          arrow_label: "自動化"
          before:
            title: "従来（Before）"
            icon: gov:citizen
            items: ["窓口来庁が必要", "紙書類への手書き提出"]
          after:
            title: "改革後（After）"
            icon: gov:card
            items: ["スマホから24時間申請", "マイナンバーカードで本人確認"]
      - title: "標準準拠移行実績"
        icon: gov:cloud
        chart:
          type: stacked-column
          legend: none
          data_labels: true
          categories: [R5, R6, R7]
          series:
            - name: 移行済
              values: [40, 85, 140]
            - name: 予定
              values: [60, 45, 25]
      - title: "画面プレビュー"
        image:
          src: "data:image/png;base64,{TINY_PNG_B64}"
          caption: "▲ 新UIイメージ"
  - height_ratio: 1.5
    cols:
      - title: "参照アーキテクチャ（行政SVGピクトグラム）"
        arch:
          direction: lr
          zones:
            - id: civic
              label: 国民・自治体側
              nodes:
                - { id: usr, label: 申請者, icon: "gov:citizen" }
                - { id: city, label: 自治体, icon: "gov:city" }
            - id: govcloud
              label: 政府共通基盤
              nodes:
                - { id: ag, label: 中央連携基盤, icon: "gov:cloud" }
                - { id: ai, label: 審査支援AI, icon: "gov:ai" }
          edges:
            - { from: usr, to: city }
            - { from: city, to: ag }
            - { from: ag, to: ai }
note: "※ 令和8年度重点計画シートより構成"
```

---

# 重点施策の中長期ロードマップ（era-timeline）

```era-timeline
title: "デジタル行財政改革 3段階ロードマップ"
eras:
  - period: "Phase 1 (2021-2023)"
    title: "基盤構築期"
    summary: "制度・共通基盤の立ち上げ"
    milestones:
      - year: "2021.09"
        label: "司令塔組織の発足"
        highlight: true
      - year: "2022"
        label: "ガバメントクラウド先行事業"
    items:
      - "重点計画の初期策定"
  - period: "Phase 2 (2024-2026)"
    title: "全国展開期"
    summary: "自治体標準化とAI導入"
    milestones:
      - year: "2024"
        label: "ガバメントAI実証開始"
        highlight: true
      - year: "2025"
        label: "主要20業務の標準準拠移行"
    items:
      - "全府省庁への横展開"
  - period: "Phase 3 (2027-)"
    title: "自立発展期"
    summary: "データ駆動型の常時改善"
    milestones:
      - year: "2027"
        label: "官民データエコシステム定着"
        highlight: true
    items:
      - "継続的サービス改善サイクル"
note: "※ 各期間の終了時期は施策により前後します"
```

---

# 共通申請ポータル画面解説（annotated-image）

```annotated-image
src: "data:image/png;base64,{TINY_PNG_B64}"
alt: "共通申請ポータル画面"
caption: "▲ 図: マイナポータル連携時の主要UIポイント"
callouts:
  - number: "1"
    label: "手続検索ボックス"
    detail: "自然文で必要な行政手続を検索"
    x: 28
    y: 22
    side: left
  - number: "2"
    label: "事前入力プレビュー"
    detail: "ベース・レジストリから自動補完"
    x: 34
    y: 72
    side: left
  - number: "3"
    label: "署名・送信ボタン"
    detail: "電子証明書によるワンタップ送信"
    x: 72
    y: 30
    side: right
  - number: "4"
    label: "処理状況トラッカー"
    detail: "審査進捗をリアルタイム通知"
    x: 74
    y: 78
    side: right
```
"##
        .replace("{TINY_PNG_B64}", TINY_PNG_B64);

        let pptx = import_markdown_to_pptx_bytes(md.as_bytes()).expect("convert dads phase4 deck");
        let deck = crate::read(&pptx).expect("read dads phase4 pptx");
        assert_eq!(deck.slides.len(), 4);

        // Built-in gov:* SVG pictograms must be registered in deck media
        assert!(
            deck.media.iter().any(|m| m.format == ibis_doc_model::MediaFormat::Svg),
            "expected built-in gov:* SVG pictograms embedded as MediaFormat::Svg"
        );

        let slide_text = |idx: usize| -> String {
            deck.slides[idx]
                .shapes
                .iter()
                .filter_map(|s| s.text_body())
                .map(|b| b.text())
                .collect::<Vec<_>>()
                .join(" ")
        };

        // Slide 2: composite policy-sheet with chart, picture(s), dashed bottleneck, chevron flow, compare rightArrow
        let s2 = &deck.slides[1];
        assert!(
            s2.shapes.iter().any(|sh| matches!(&sh.kind, ShapeKind::Chart(c) if c.groups[0].grouping == ibis_doc_model::Grouping::Stacked)),
            "expected native stacked chart inside composite policy-sheet"
        );
        assert!(
            s2.shapes.iter().any(|sh| matches!(&sh.kind, ShapeKind::Auto(a) if a.stroke.as_ref().map(|st| st.dash) == Some(ibis_doc_model::LineDash::Dash))),
            "expected dashed bottleneck border inside composite policy-sheet"
        );
        assert!(
            s2.shapes.iter().any(|sh| matches!(&sh.kind, ShapeKind::Auto(a) if a.geometry.preset_name() == Some("chevron"))),
            "expected chevron shapes in policy-sheet chevron-flow"
        );
        assert!(
            s2.shapes.iter().any(|sh| matches!(&sh.kind, ShapeKind::Auto(a) if a.geometry.preset_name() == Some("rightArrow"))),
            "expected rightArrow connectors in policy-sheet compare/arrow_between"
        );
        assert!(
            s2.shapes.iter().filter(|sh| matches!(&sh.kind, ShapeKind::Picture(_))).count() >= 5,
            "expected embedded PNG image + gov:* SVG pictogram pictures inside composite policy-sheet"
        );
        let s2_txt = slide_text(1);
        assert!(
            s2_txt.contains("従来（Before）") && s2_txt.contains("改革後（After）") && s2_txt.contains("▲ 新UIイメージ"),
            "missing compare/image text in policy-sheet: {s2_txt}"
        );

        // Slide 3: era-timeline with 3 chevron headers & highlighted milestones
        let s3 = &deck.slides[2];
        let chev_count = s3
            .shapes
            .iter()
            .filter(|sh| matches!(&sh.kind, ShapeKind::Auto(a) if a.geometry.preset_name() == Some("chevron")))
            .count();
        assert_eq!(chev_count, 3, "expected 3 progressive chevron headers in era-timeline");
        let s3_txt = slide_text(2);
        assert!(
            s3_txt.contains("基盤構築期") && s3_txt.contains("全国展開期") && s3_txt.contains("自立発展期"),
            "missing era headings: {s3_txt}"
        );

        // Slide 4: annotated-image with picture + 4 ellipse pins + caption
        let s4 = &deck.slides[3];
        let ellipse_pins = s4
            .shapes
            .iter()
            .filter(|sh| matches!(&sh.kind, ShapeKind::Auto(a) if a.geometry == ibis_doc_model::Geometry::Ellipse))
            .count();
        assert_eq!(ellipse_pins, 4, "expected 4 numbered pin ellipses in annotated-image");
        let s4_txt = slide_text(3);
        assert!(
            s4_txt.contains("手続検索ボックス") && s4_txt.contains("マイナポータル連携時"),
            "missing annotated-image callouts/caption: {s4_txt}"
        );

        for (idx, slide) in deck.slides.iter().enumerate() {
            let diags = slide_layout::diagnose_slide_layout_with_size(slide, idx, deck.slide_size);
            let geom_issues: Vec<_> = diags
                .iter()
                .filter(|d| matches!(d.kind, "out_of_bounds" | "shape_overlap" | "text_overflow"))
                .collect();
            assert!(
                geom_issues.is_empty(),
                "DADS phase4 slide {} has geometric layout issues: {:?}",
                idx + 1,
                geom_issues
            );
        }
    }
