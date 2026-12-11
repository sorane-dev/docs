// SPDX-License-Identifier: AGPL-3.0-only
//! Export a domestic JPY commercial invoice from a named two-sheet workbook.

use std::collections::BTreeMap;
use std::fmt::Write;

use chrono::NaiveDate;
use ibis_doc_model::sheet::{CellValue, Sheet};
use ibis_doc_model::sheet_calc::sheet_of_slide;

use crate::Error;
use crate::format_util::escape_xml;

const MAX_LINES: usize = 1_000;
const MAX_INTEGER: u64 = 999_999_999_999_999;
const HEADERS: [&str; 4] = ["item", "quantity", "unit_price_jpy", "tax_rate"];

/// Generate a JP PINT Standard Invoice (380). Input text and integer amounts
/// are read from the workbook model so shared strings and inline strings agree.
pub fn invoice_from_xlsx(bytes: &[u8]) -> Result<String, Error> {
    invoice_from_workbook(&crate::read_xlsx(bytes)?)
}

/// Generate from the current spreadsheet, including edits made in the editor.
pub fn invoice_from_workbook(workbook: &ibis_doc_model::Presentation) -> Result<String, Error> {
    let sheet = |name: &str| {
        let mut sheets = workbook
            .slides
            .iter()
            .filter(|slide| slide.name.as_deref() == Some(name));
        let selected = sheets
            .next()
            .and_then(sheet_of_slide)
            .ok_or_else(|| Error::new(format!("Missing {name} worksheet")))?;
        if sheets.next().is_some() {
            return Err(Error::new(format!("Duplicate {name} worksheet")));
        }
        sheet_rows(selected, name)
    };
    let invoice = sheet("Invoice")?;
    let lines = sheet("Lines")?;
    generate(&invoice, &lines)
}

type Rows = BTreeMap<u32, BTreeMap<u32, String>>;

fn sheet_rows(sheet: &Sheet, name: &str) -> Result<Rows, Error> {
    let mut rows = Rows::new();
    for cell in sheet.cells.iter() {
        let address = || {
            format!(
                "{name}!{}",
                ibis_doc_model::cell_name(cell.column, cell.row)
            )
        };
        if cell.formula.is_some() {
            return Err(Error::new(format!("{} must be a literal value", address())));
        }
        let value = match &cell.value {
            CellValue::Empty => continue,
            CellValue::Text(text) if text.trim().is_empty() => continue,
            CellValue::Text(text) => text.trim().to_owned(),
            CellValue::Number(value)
                if value.is_finite()
                    && value.fract() == 0.0
                    && *value >= 0.0
                    && *value <= MAX_INTEGER as f64 =>
            {
                (*value as u64).to_string()
            }
            _ => {
                return Err(Error::new(format!(
                    "{} must be text or a nonnegative integer",
                    address()
                )));
            }
        };
        rows.entry(cell.row).or_default().insert(cell.column, value);
        if rows.len() > MAX_LINES + 1 {
            return Err(Error::new(format!("Too many rows on {name}")));
        }
    }
    Ok(rows)
}

fn cell(row: &BTreeMap<u32, String>, column: u32) -> &str {
    row.get(&column).map(String::as_str).unwrap_or_default()
}

fn generate(invoice: &Rows, lines: &Rows) -> Result<String, Error> {
    let keys = [
        "number",
        "issue_date",
        "due_date",
        "period_start",
        "period_end",
        "seller_name",
        "seller_registration",
        "buyer_name",
        "buyer_endpoint",
        "tax_rounding",
    ];
    let mut fields = BTreeMap::new();
    for row in invoice.values() {
        let key = cell(row, 0);
        let value = cell(row, 1);
        if !keys.contains(&key)
            || row.len() != 2
            || value.is_empty()
            || fields.insert(key, value).is_some()
        {
            return Err(Error::new(format!(
                "Unknown, missing, or repeated Invoice field: {key}"
            )));
        }
    }
    let field = |key: &str| {
        fields
            .get(key)
            .copied()
            .ok_or_else(|| Error::new(format!("Missing Invoice field: {key}")))
    };
    let number = field("number")?;
    let issue_date = date(field("issue_date")?)?;
    let due_date = date(field("due_date")?)?;
    if due_date < issue_date {
        return Err(Error::new("Due date precedes issue date"));
    }
    let period_start = date(field("period_start")?)?;
    let period_end = date(field("period_end")?)?;
    if period_end < period_start {
        return Err(Error::new("Invoice period ends before it starts"));
    }
    let seller = field("seller_name")?;
    let registration = field("seller_registration")?;
    let seller_endpoint = registration
        .strip_prefix('T')
        .filter(|value| company_number(value))
        .ok_or_else(|| Error::new("Seller registration must be T plus 13 digits"))?;
    let buyer = field("buyer_name")?;
    let buyer_endpoint = field("buyer_endpoint")?;
    if !company_number(buyer_endpoint) {
        return Err(Error::new(
            "Buyer endpoint must be a 13-digit Japanese corporate number",
        ));
    }
    let rounding = match field("tax_rounding")? {
        "floor" => 0,
        "half-up" => 50,
        "ceil" => 99,
        _ => return Err(Error::new("Tax rounding must be floor, half-up, or ceil")),
    };
    if !lines.get(&0).is_some_and(|row| {
        row.len() == HEADERS.len()
            && HEADERS
                .iter()
                .enumerate()
                .all(|(column, name)| cell(row, column as u32) == *name)
    }) {
        return Err(Error::new(
            "Lines headers must be item, quantity, unit_price_jpy, tax_rate",
        ));
    }
    let mut buckets = BTreeMap::new();
    let mut items = String::new();
    for (id, (row_number, row)) in lines.range(1..).enumerate() {
        let name = cell(row, 0);
        if row.len() != HEADERS.len() || name.is_empty() {
            return Err(Error::new(format!(
                "Incomplete invoice line at Lines row {}",
                row_number + 1
            )));
        }
        let quantity = integer(cell(row, 1))?;
        let price = integer(cell(row, 2))?;
        if quantity == 0 {
            return Err(Error::new("Invoice line quantity must be positive"));
        }
        let rate = integer(cell(row, 3))?;
        let category = tax_category(rate)?;
        let net = u128::from(quantity) * u128::from(price);
        let net = amount(net)?;
        *buckets.entry(rate).or_insert(0u128) += u128::from(net);
        let id = id + 1;
        items.push_str("<cac:InvoiceLine>");
        element(&mut items, "ID", id);
        write!(
            items,
            "<cbc:InvoicedQuantity unitCode=\"H87\">{quantity}</cbc:InvoicedQuantity>"
        )
        .unwrap();
        money(&mut items, "LineExtensionAmount", net);
        items.push_str("<cac:Item>");
        element(&mut items, "Name", escape_xml(name));
        tax_data(&mut items, "ClassifiedTaxCategory", category, rate);
        items.push_str("</cac:Item><cac:Price>");
        money(&mut items, "PriceAmount", price);
        items.push_str("</cac:Price></cac:InvoiceLine>\n");
    }
    if buckets.is_empty() {
        return Err(Error::new("At least one invoice line is required"));
    }
    let subtotal = amount(buckets.values().sum())?;
    let mut tax = 0u128;
    let mut breakdown = String::new();
    for (rate, net) in buckets {
        let category_tax = (net * u128::from(rate) + rounding) / 100;
        tax += category_tax;
        breakdown.push_str("<cac:TaxSubtotal>");
        money(&mut breakdown, "TaxableAmount", amount(net)?);
        money(&mut breakdown, "TaxAmount", amount(category_tax)?);
        tax_data(&mut breakdown, "TaxCategory", tax_category(rate)?, rate);
        breakdown.push_str("</cac:TaxSubtotal>\n");
    }
    let payable = amount(u128::from(subtotal) + tax)?;
    let mut xml = String::from(concat!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
        "<Invoice xmlns=\"urn:oasis:names:specification:ubl:schema:xsd:Invoice-2\"",
        " xmlns:cac=\"urn:oasis:names:specification:ubl:schema:xsd:CommonAggregateComponents-2\"",
        " xmlns:cbc=\"urn:oasis:names:specification:ubl:schema:xsd:CommonBasicComponents-2\">\n",
    ));
    element(
        &mut xml,
        "CustomizationID",
        "urn:peppol:pint:billing-1@jp-1",
    );
    element(&mut xml, "ProfileID", "urn:peppol:bis:billing");
    element(&mut xml, "ID", escape_xml(number));
    element(&mut xml, "IssueDate", issue_date);
    element(&mut xml, "DueDate", due_date);
    element(&mut xml, "InvoiceTypeCode", 380);
    element(&mut xml, "DocumentCurrencyCode", "JPY");
    xml.push_str("<cac:InvoicePeriod>");
    element(&mut xml, "StartDate", period_start);
    element(&mut xml, "EndDate", period_end);
    xml.push_str("</cac:InvoicePeriod>");
    party(
        &mut xml,
        "AccountingSupplierParty",
        seller_endpoint,
        seller,
        Some(registration),
    );
    party(
        &mut xml,
        "AccountingCustomerParty",
        buyer_endpoint,
        buyer,
        None,
    );
    xml.push_str("<cac:TaxTotal>");
    money(&mut xml, "TaxAmount", amount(tax)?);
    xml.push_str(&breakdown);
    xml.push_str("</cac:TaxTotal><cac:LegalMonetaryTotal>");
    money(&mut xml, "LineExtensionAmount", subtotal);
    money(&mut xml, "TaxExclusiveAmount", subtotal);
    money(&mut xml, "TaxInclusiveAmount", payable);
    money(&mut xml, "PayableAmount", payable);
    xml.push_str("</cac:LegalMonetaryTotal>\n");
    xml.push_str(&items);
    xml.push_str("</Invoice>\n");
    roxmltree::Document::parse(&xml)
        .map_err(|error| Error::new(format!("Invalid invoice XML: {error}")))?;
    Ok(xml)
}

fn company_number(value: &str) -> bool {
    value.len() == 13 && value.bytes().all(|byte| byte.is_ascii_digit())
}

fn date(value: &str) -> Result<NaiveDate, Error> {
    NaiveDate::parse_from_str(value, "%Y-%m-%d")
        .ok()
        .filter(|date| date.format("%Y-%m-%d").to_string() == value && value.len() == 10)
        .ok_or_else(|| Error::new(format!("Invalid invoice date: {value}")))
}

fn integer(value: &str) -> Result<u64, Error> {
    value
        .parse::<u64>()
        .ok()
        .filter(|&number| number <= MAX_INTEGER)
        .ok_or_else(|| Error::new(format!("Expected a nonnegative integer: {value}")))
}

fn amount(value: u128) -> Result<u64, Error> {
    u64::try_from(value)
        .ok()
        .filter(|&amount| amount <= MAX_INTEGER)
        .ok_or_else(|| Error::new("Invoice amount exceeds the supported range"))
}

fn tax_category(rate: u64) -> Result<&'static str, Error> {
    match rate {
        10 => Ok("S"),
        8 => Ok("AA"),
        0 => Ok("E"),
        _ => Err(Error::new(
            "Supported rates are 10 (standard), 8 (reduced), and 0 (exempt)",
        )),
    }
}

fn element(xml: &mut String, name: &str, value: impl std::fmt::Display) {
    writeln!(xml, "<cbc:{name}>{value}</cbc:{name}>").unwrap();
}

fn money(xml: &mut String, name: &str, amount: u64) {
    writeln!(xml, "<cbc:{name} currencyID=\"JPY\">{amount}</cbc:{name}>").unwrap();
}

fn tax_data(xml: &mut String, tag: &str, category: &str, rate: u64) {
    writeln!(xml, "<cac:{tag}>").unwrap();
    element(xml, "ID", category);
    element(xml, "Percent", rate);
    xml.push_str("<cac:TaxScheme><cbc:ID>VAT</cbc:ID></cac:TaxScheme>");
    writeln!(xml, "</cac:{tag}>").unwrap();
}

fn party(xml: &mut String, tag: &str, endpoint: &str, name: &str, registration: Option<&str>) {
    writeln!(
        xml,
        "<cac:{tag}><cac:Party><cbc:EndpointID schemeID=\"0188\">{endpoint}</cbc:EndpointID>"
    )
    .unwrap();
    xml.push_str("<cac:PostalAddress><cac:Country><cbc:IdentificationCode>JP</cbc:IdentificationCode></cac:Country></cac:PostalAddress>");
    if let Some(registration) = registration {
        xml.push_str("<cac:PartyTaxScheme>");
        element(xml, "CompanyID", registration);
        xml.push_str("<cac:TaxScheme><cbc:ID>VAT</cbc:ID></cac:TaxScheme></cac:PartyTaxScheme>");
    }
    xml.push_str("<cac:PartyLegalEntity>");
    element(xml, "RegistrationName", escape_xml(name));
    writeln!(xml, "</cac:PartyLegalEntity></cac:Party></cac:{tag}>").unwrap();
}

const UBL_INVOICE_NS: &str = "urn:oasis:names:specification:ubl:schema:xsd:Invoice-2";
const UBL_CREDIT_NOTE_NS: &str = "urn:oasis:names:specification:ubl:schema:xsd:CreditNote-2";

/// Returns `true` if `data` is a UBL 2.1 Invoice or CreditNote XML (JP PINT / Peppol BIS).
pub fn is_ubl_invoice(data: &[u8]) -> bool {
    crate::format_util::matches_xml_root(data, |name, namespace| {
        (name == "Invoice" && namespace == UBL_INVOICE_NS)
            || (name == "CreditNote" && namespace == UBL_CREDIT_NOTE_NS)
    })
}

fn ubl_child_text<'a>(node: roxmltree::Node<'a, 'a>, local: &str) -> Option<&'a str> {
    node.children()
        .find(|n| n.is_element() && n.tag_name().name() == local)
        .and_then(|n| n.text())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn ubl_desc_text<'a>(node: roxmltree::Node<'a, 'a>, local: &str) -> Option<&'a str> {
    node.descendants()
        .find(|n| n.is_element() && n.tag_name().name() == local)
        .and_then(|n| n.text())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// Parse a JP PINT / Peppol BIS / UBL 2.1 Invoice or CreditNote XML into Markdown.
pub fn to_markdown(data: &[u8]) -> Result<String, Error> {
    let text = crate::format_util::decode_xml_bytes(data);
    let doc = crate::format_util::parse_xml_bounded(
        &text,
        "UBL / JP PINT XML",
        crate::format_util::DEFAULT_MAX_XML_BYTES,
        crate::format_util::DEFAULT_MAX_XML_NODES,
    )?;
    let root = doc.root_element();
    let root_name = root.tag_name().name();
    let is_credit_note = root_name == "CreditNote";
    if !matches!(
        (root_name, root.default_namespace()),
        ("Invoice", Some(UBL_INVOICE_NS)) | ("CreditNote", Some(UBL_CREDIT_NOTE_NS))
    ) {
        return Err(Error::new("Not a UBL 2.1 Invoice or CreditNote XML"));
    }

    let esc = crate::format_util::escape_md_cell;
    let customization = ubl_child_text(root, "CustomizationID").unwrap_or("-");
    let profile = ubl_child_text(root, "ProfileID").unwrap_or("-");
    let id = ubl_child_text(root, "ID").unwrap_or("-");
    let issue_date = ubl_child_text(root, "IssueDate").unwrap_or("-");
    let due_date = ubl_child_text(root, "DueDate").unwrap_or("-");
    let currency = ubl_child_text(root, "DocumentCurrencyCode").unwrap_or("-");
    let is_jp_pint = customization.contains("pint") && customization.contains("jp");

    let supplier = root
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "AccountingSupplierParty");
    let customer = root
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "AccountingCustomerParty");
    let supplier_name = supplier
        .and_then(|n| ubl_desc_text(n, "RegistrationName").or_else(|| ubl_desc_text(n, "Name")))
        .unwrap_or("-");
    let supplier_tax_id = supplier.and_then(|n| {
        n.descendants()
            .find(|c| c.is_element() && c.tag_name().name() == "PartyTaxScheme")
            .and_then(|pts| ubl_desc_text(pts, "CompanyID"))
    });
    let customer_name = customer
        .and_then(|n| ubl_desc_text(n, "RegistrationName").or_else(|| ubl_desc_text(n, "Name")))
        .unwrap_or("-");

    let monetary = root
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "LegalMonetaryTotal");
    let tax_excl = monetary
        .and_then(|m| ubl_child_text(m, "TaxExclusiveAmount"))
        .unwrap_or("-");
    let tax_incl = monetary
        .and_then(|m| ubl_child_text(m, "TaxInclusiveAmount"))
        .unwrap_or("-");
    let payable = monetary
        .and_then(|m| ubl_child_text(m, "PayableAmount"))
        .unwrap_or("-");
    let tax_total = root
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "TaxTotal")
        .and_then(|t| ubl_child_text(t, "TaxAmount"))
        .unwrap_or("-");

    let mut md = String::new();
    let kind_label = match (is_jp_pint, is_credit_note) {
        (true, false) => "JP PINT デジタルインボイス (請求書)",
        (true, true) => "JP PINT デジタルインボイス (クレジットノート)",
        (false, false) => "Peppol BIS / UBL 2.1 Invoice",
        (false, true) => "Peppol BIS / UBL 2.1 CreditNote",
    };
    let _ = writeln!(md, "# {kind_label} — {id}\n");
    md.push_str("| 項目 | 値 |\n| --- | --- |\n");
    let _ = writeln!(md, "| 請求書番号 (ID) | `{}` |", esc(id));
    let _ = writeln!(md, "| 発行日 / 支払期日 | `{}` / `{}` |", esc(issue_date), esc(due_date));
    let _ = writeln!(md, "| 通貨 | `{}` |", esc(currency));
    let _ = writeln!(md, "| 売手 (Supplier) | {} |", esc(supplier_name));
    if let Some(tid) = supplier_tax_id {
        let _ = writeln!(md, "| 登録番号 / Tax ID | `{}` |", esc(tid));
    }
    let _ = writeln!(md, "| 買手 (Customer) | {} |", esc(customer_name));
    let _ = writeln!(md, "| 税抜合計 | {tax_excl} {currency} |");
    let _ = writeln!(md, "| 消費税合計 | {tax_total} {currency} |");
    let _ = writeln!(md, "| 税込合計 / 支払請求額 | **{payable} {currency}** (税込: {tax_incl}) |");
    let _ = writeln!(md, "| CustomizationID | `{}` |", esc(customization));
    let _ = writeln!(md, "| ProfileID | `{}` |", esc(profile));

    // Tax breakdown
    let subtotals: Vec<_> = root
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "TaxSubtotal")
        .collect();
    if !subtotals.is_empty() {
        md.push_str("\n## 税率別内訳\n\n| 税区分 | 税率 (%) | 課税対象額 | 税額 |\n| --- | ---: | ---: | ---: |\n");
        for sub in subtotals {
            let cat = sub
                .children()
                .find(|n| n.is_element() && n.tag_name().name() == "TaxCategory");
            let cat_id = cat.and_then(|c| ubl_child_text(c, "ID")).unwrap_or("-");
            let pct = cat.and_then(|c| ubl_child_text(c, "Percent")).unwrap_or("-");
            let taxable = ubl_child_text(sub, "TaxableAmount").unwrap_or("-");
            let tax = ubl_child_text(sub, "TaxAmount").unwrap_or("-");
            let _ = writeln!(md, "| `{cat_id}` | {pct} | {taxable} | {tax} |");
        }
    }

    // Invoice lines
    let line_tag = if is_credit_note { "CreditNoteLine" } else { "InvoiceLine" };
    let qty_tag = if is_credit_note { "CreditedQuantity" } else { "InvoicedQuantity" };
    let lines: Vec<_> = root
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == line_tag)
        .collect();
    if !lines.is_empty() {
        md.push_str("\n## 明細行\n\n| 行ID | 品目 | 数量 | 単価 | 金額 | 税区分 (%) |\n| --- | --- | ---: | ---: | ---: | --- |\n");
        for line in lines.into_iter().take(500) {
            let lid = ubl_child_text(line, "ID").unwrap_or("-");
            let qty = ubl_child_text(line, qty_tag).unwrap_or("-");
            let ext = ubl_child_text(line, "LineExtensionAmount").unwrap_or("-");
            let item = line
                .children()
                .find(|n| n.is_element() && n.tag_name().name() == "Item");
            let name = item
                .and_then(|i| ubl_child_text(i, "Name"))
                .unwrap_or("-");
            let tax_cat = item.and_then(|i| {
                i.children()
                    .find(|n| n.is_element() && n.tag_name().name() == "ClassifiedTaxCategory")
            });
            let cat_id = tax_cat.and_then(|c| ubl_child_text(c, "ID")).unwrap_or("-");
            let pct = tax_cat.and_then(|c| ubl_child_text(c, "Percent")).unwrap_or("-");
            let price = line
                .children()
                .find(|n| n.is_element() && n.tag_name().name() == "Price")
                .and_then(|p| ubl_child_text(p, "PriceAmount"))
                .unwrap_or("-");
            let _ = writeln!(
                md,
                "| `{}` | {} | {} | {} | {} | `{}` ({}%) |",
                esc(lid),
                esc(name),
                esc(qty),
                esc(price),
                esc(ext),
                esc(cat_id),
                esc(pct)
            );
        }
    }

    Ok(md)
}

pub fn open(data: &[u8]) -> Result<crate::Opened, Error> {
    let md = to_markdown(data)?;
    crate::markdown::open_markdown(md.into_bytes())
}

fn txt(s: &str) -> CellValue {
    CellValue::Text(s.to_string().into())
}

fn num_cell(s: &str) -> CellValue {
    s.trim()
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .map(CellValue::Number)
        .unwrap_or_else(|| txt(s))
}

/// Open a JP PINT / Peppol BIS / UBL 2.1 Invoice XML as a two-sheet (`Invoice`, `Lines`) workbook.
pub fn invoice_to_workbook(data: &[u8]) -> Result<crate::Opened, Error> {
    let text = crate::format_util::decode_xml_bytes(data);
    let doc = crate::format_util::parse_xml_bounded(
        &text,
        "UBL / JP PINT XML",
        crate::format_util::DEFAULT_MAX_XML_BYTES,
        crate::format_util::DEFAULT_MAX_XML_NODES,
    )?;
    let root = doc.root_element();
    let root_name = root.tag_name().name();
    let is_credit_note = root_name == "CreditNote";
    if !matches!(
        (root_name, root.default_namespace()),
        ("Invoice", Some(UBL_INVOICE_NS)) | ("CreditNote", Some(UBL_CREDIT_NOTE_NS))
    ) {
        return Err(Error::new("Not a UBL 2.1 Invoice or CreditNote XML"));
    }

    let supplier = root
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "AccountingSupplierParty");
    let customer = root
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "AccountingCustomerParty");
    let supplier_name = supplier
        .and_then(|n| ubl_desc_text(n, "RegistrationName").or_else(|| ubl_desc_text(n, "Name")))
        .unwrap_or("");
    let supplier_reg = supplier
        .and_then(|n| {
            n.descendants()
                .find(|c| c.is_element() && c.tag_name().name() == "PartyTaxScheme")
                .and_then(|pts| ubl_desc_text(pts, "CompanyID"))
        })
        .unwrap_or("");
    let customer_name = customer
        .and_then(|n| ubl_desc_text(n, "RegistrationName").or_else(|| ubl_desc_text(n, "Name")))
        .unwrap_or("");
    let customer_endpoint = customer
        .and_then(|n| ubl_desc_text(n, "EndpointID"))
        .unwrap_or("");

    let period = root
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "InvoicePeriod");
    let invoice_rows = vec![
        vec![txt("number"), txt(ubl_child_text(root, "ID").unwrap_or(""))],
        vec![txt("issue_date"), txt(ubl_child_text(root, "IssueDate").unwrap_or(""))],
        vec![txt("due_date"), txt(ubl_child_text(root, "DueDate").unwrap_or(""))],
        vec![
            txt("period_start"),
            txt(period.and_then(|p| ubl_child_text(p, "StartDate")).unwrap_or("")),
        ],
        vec![
            txt("period_end"),
            txt(period.and_then(|p| ubl_child_text(p, "EndDate")).unwrap_or("")),
        ],
        vec![txt("seller_name"), txt(supplier_name)],
        vec![txt("seller_registration"), txt(supplier_reg)],
        vec![txt("buyer_name"), txt(customer_name)],
        vec![txt("buyer_endpoint"), txt(customer_endpoint)],
        vec![
            txt("currency"),
            txt(ubl_child_text(root, "DocumentCurrencyCode").unwrap_or("JPY")),
        ],
    ];

    let line_tag = if is_credit_note { "CreditNoteLine" } else { "InvoiceLine" };
    let qty_tag = if is_credit_note { "CreditedQuantity" } else { "InvoicedQuantity" };
    let mut line_rows = vec![vec![
        txt("item"),
        txt("quantity"),
        txt("unit_price"),
        txt("tax_rate"),
        txt("line_amount"),
    ]];
    for line in root
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == line_tag)
        .take(MAX_LINES)
    {
        let item = line
            .children()
            .find(|n| n.is_element() && n.tag_name().name() == "Item");
        let name = item.and_then(|i| ubl_child_text(i, "Name")).unwrap_or("");
        let qty = ubl_child_text(line, qty_tag).unwrap_or("1");
        let price = line
            .children()
            .find(|n| n.is_element() && n.tag_name().name() == "Price")
            .and_then(|p| ubl_child_text(p, "PriceAmount"))
            .unwrap_or("0");
        let rate = item
            .and_then(|i| {
                i.children()
                    .find(|n| n.is_element() && n.tag_name().name() == "ClassifiedTaxCategory")
            })
            .and_then(|c| ubl_child_text(c, "Percent"))
            .unwrap_or("0");
        let amt = ubl_child_text(line, "LineExtensionAmount").unwrap_or("0");
        line_rows.push(vec![
            txt(name),
            num_cell(qty),
            num_cell(price),
            num_cell(rate),
            num_cell(amt),
        ]);
    }

    crate::workbook_assembly::assemble(|tpl| {
        Ok(vec![
            (
                "Invoice".to_string(),
                crate::workbook_assembly::table_sheet(tpl, invoice_rows)?,
            ),
            (
                "Lines".to_string(),
                crate::workbook_assembly::table_sheet(tpl, line_rows)?,
            ),
        ])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = r#"<!-- xlsx-sheet {"name":"Invoice"} -->

| number | SYN-001 |
| --- | --- |
| issue_date | 2026-12-04 |
| due_date | 2026-12-31 |
| period_start | 2026-11-01 |
| period_end | 2026-11-30 |
| seller_name | 合成商事 & 企画 |
| seller_registration | T1234567890123 |
| buyer_name | 合成物産 |
| buyer_endpoint | 3210987654321 |
| tax_rounding | half-up |

<!-- xlsx-sheet {"name":"Lines"} -->

| item | quantity | unit_price_jpy | tax_rate |
| --- | ---: | ---: | ---: |
| 備品 | 1 | 105 | 10 |
| 飲料 | 1 | 107 | 8 |
| 非課税品 | 1 | 25 | 0 |
"#;

    #[test]
    fn generates_and_roundtrips_jp_pint_invoice() {
        // The first row of the Invoice sheet is data, even when it is displayed
        // as a Markdown table header by the fixture builder.
        let xlsx = crate::markdown::import_markdown_to_xlsx_bytes(EXAMPLE.as_bytes()).unwrap();
        let xml = invoice_from_xlsx(&xlsx).unwrap();
        assert!(xml.contains("合成商事 &amp; 企画"));
        assert!(xml.contains("<cbc:PayableAmount currencyID=\"JPY\">257</cbc:PayableAmount>"));
        assert!(xml.contains("<cbc:ID>AA</cbc:ID>"));
        assert!(xml.contains("<cbc:ID>E</cbc:ID>"));

        assert!(is_ubl_invoice(xml.as_bytes()));
        let md = to_markdown(xml.as_bytes()).unwrap();
        assert!(md.contains("JP PINT デジタルインボイス"));
        assert!(md.contains("SYN-001"));
        assert!(md.contains("T1234567890123"));
        assert!(md.contains("257 JPY"));
        assert!(md.contains("備品"));
    }

    #[test]
    fn rejects_unsupported_rates() {
        let example = EXAMPLE.replace("| 107 | 8 |", "| 107 | 5 |");
        let xlsx = crate::markdown::import_markdown_to_xlsx_bytes(example.as_bytes()).unwrap();
        assert!(
            invoice_from_xlsx(&xlsx)
                .err()
                .unwrap()
                .to_string()
                .contains("Supported rates")
        );
    }
}
