//! Il foglio Tabelle resta una trascrizione. Dati contiene tabelle Excel
//! distinte e numeri utilizzabili in formule, senza interpretare codici o formule.
use super::*;

// Le sequenze tipo _x0041_ rappresentano caratteri speciali in SpreadsheetML.
// Proteggi l'underscore per non alterare codici inventario e stringhe letterali.
pub(super) fn literal(value: &str) -> String {
    let mut out = String::new();
    for (i, c) in value.char_indices() {
        let rest = &value.as_bytes()[i..];
        if c == '_'
            && rest.len() >= 7
            && matches!(rest[1], b'x' | b'X')
            && rest[2..6].iter().all(u8::is_ascii_hexdigit)
            && rest[6] == b'_'
        {
            out.push_str("_x005F_");
        } else {
            out.push(c);
        }
    }
    escape(&out)
}

struct Number {
    value: String,
    format: usize,
}

fn number(input: &str) -> Option<Number> {
    let mut s = input.trim();
    if s.is_empty() || s.len() > 64 {
        return None;
    }
    let bracket = s.starts_with('(') && s.ends_with(')');
    if bracket {
        s = s[1..s.len() - 1].trim();
    }
    let mut negative = bracket;
    let mut euro = false;
    for _ in 0..2 {
        if let Some(t) = s.strip_prefix(['-', '−']).filter(|_| !negative) {
            negative = true;
            s = t.trim_start();
        } else if let Some(t) = s
            .strip_prefix('€')
            .or_else(|| s.strip_suffix('€'))
            .filter(|_| !euro)
        {
            euro = true;
            s = t.trim();
        }
    }
    let percent = !euro && s.ends_with('%');
    if percent {
        s = s.strip_suffix('%')?.trim_end();
    }
    if !s.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    // Un separatore isolato con tre cifre può indicare i decimali o le migliaia.
    // In assenza di altri indizi non indovinare il valore.
    let decimal = match (s.rfind(','), s.rfind('.')) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (Some(i), None) | (None, Some(i)) if !s[..i].contains([',', '.']) => {
            if s.len() == i + 4 && i <= 3 && &s[..i] != "0" {
                return None;
            }
            Some(i)
        }
        _ => None,
    };
    let (main, fraction) = if let Some(i) = decimal {
        let f = &s[i + 1..];
        if f.is_empty()
            || f.len() > 6
            || !f.bytes().all(|c| c.is_ascii_digit())
            || s[..i].contains(s.as_bytes()[i] as char)
        {
            return None;
        }
        (&s[..i], f)
    } else {
        (s, "")
    };
    let mut whole = String::new();
    if let Some(sep) = main.chars().find(|c| !c.is_ascii_digit()) {
        if !matches!(sep, ',' | '.' | ' ' | '\u{a0}' | '\u{202f}')
            || (decimal.is_none() && !matches!(sep, ',' | '.'))
        {
            return None;
        }
        for (i, group) in main.split(sep).enumerate() {
            if group.is_empty()
                || group.len() > 3
                || (i > 0 && group.len() != 3)
                || !group.bytes().all(|v| v.is_ascii_digit())
            {
                return None;
            }
            whole.push_str(group);
        }
    } else {
        whole.push_str(main);
    }
    if (whole.len() > 1 && whole.starts_with('0')) || whole.len() + fraction.len() > 15 {
        return None;
    }
    let digits = fraction.len();
    let mut value = if percent {
        let all = format!("{whole}{fraction}");
        let places = digits + 2;
        if all.len() <= places {
            format!("0.{}{all}", "0".repeat(places - all.len()))
        } else {
            let (l, r) = all.split_at(all.len() - places);
            format!("{l}.{r}")
        }
    } else if fraction.is_empty() {
        whole
    } else {
        format!("{whole}.{fraction}")
    };
    if negative {
        value.insert(0, '-');
    }
    let format = 1
        + digits
        + if euro {
            7
        } else if percent {
            14
        } else {
            0
        };
    Some(Number { value, format })
}

fn identifier(label: &str) -> bool {
    label
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .any(|s| {
            matches!(
                s,
                "id" | "cod"
                    | "codice"
                    | "codici"
                    | "code"
                    | "iban"
                    | "tel"
                    | "telefono"
                    | "cellulare"
                    | "fax"
                    | "cap"
                    | "matricola"
                    | "partita"
                    | "seriale"
                    | "sku"
                    | "zip"
                    | "protocollo"
                    | "targa"
            )
        })
}

fn styles(ns: &str) -> String {
    let mut formats = String::new();
    let mut xfs = String::from(r#"<xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/>"#);
    for id in 0..21 {
        let decimals = id % 7;
        let mut code = String::from("#,##0");
        if decimals > 0 {
            code.push('.');
            code.push_str(&"0".repeat(decimals));
        }
        match id / 7 {
            1 => code.push_str(" &quot;€&quot;"),
            2 => code.push('%'),
            _ => (),
        }
        let num = id + 164;
        formats.push_str(&format!(
            r#"<numFmt numFmtId="{num}" formatCode="{code}"/>"#
        ));
        xfs.push_str(&format!(r#"<xf numFmtId="{num}" fontId="0" fillId="0" borderId="0" xfId="0" applyNumberFormat="1"/>"#));
    }
    format!(
        r#"<styleSheet xmlns="{ns}"><numFmts count="21">{formats}</numFmts><fonts count="1"><font><sz val="11"/><name val="Calibri"/></font></fonts><fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills><borders count="1"><border><left/><right/><top/><bottom/><diagonal/></border></borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs><cellXfs count="22">{xfs}</cellXfs><cellStyles count="1"><cellStyle name="Normal" xfId="0" builtinId="0"/></cellStyles></styleSheet>"#
    )
}

#[derive(Default)]
pub(super) struct Data {
    row: usize,
    body: String,
    ranges: Vec<(String, Vec<String>)>,
    columns: usize,
}
impl Data {
    pub(super) fn append(&mut self, table: &Table<'_>, page: i32) -> Result<()> {
        let index = self.ranges.len() + 1;
        if index > 4096 || self.row + table.rows.len() + 2 > 1_048_576 {
            return Err("Troppe tabelle per Excel. Esporta il PDF in più parti.".into());
        }
        let mut names = vec![];
        for value in table.values(&table.rows[0]) {
            let Some(name) = value else {
                break;
            };
            if name.trim().is_empty()
                || name.encode_utf16().count() > 255
                || number(name).is_some()
                || names
                    .iter()
                    .any(|other: &String| other.to_lowercase() == name.to_lowercase())
            {
                break;
            }
            names.push(name.to_owned());
        }
        let count = table.reference.len();
        self.columns = self.columns.max(count);
        let header = names.len() == count
            && table
                .rows
                .iter()
                .skip(1)
                .take(16)
                .flat_map(|r| &r.cells)
                .any(|c| number(&c.value).is_some());
        if !header {
            names = (1..=count)
                .map(|i| crate::localized!("Colonna {i}" => "Column {i}"))
                .collect();
        }
        self.row += 1;
        let title = self.row;
        let caption =
            crate::localized!("Pagina {page} · Tabella {index}" => "Page {page} · Table {index}");
        self.body.push_str(&format!(
            r#"<row r="{title}"><c r="A{title}" t="inlineStr"><is><t>{caption}</t></is></c></row>"#
        ));
        self.row += 1;
        let start = self.row;
        self.body.push_str(&format!(r#"<row r="{start}">"#));
        let mut ids = Vec::new();
        for (i, name) in names.iter().enumerate() {
            ids.push(identifier(name));
            self.body.push_str(&format!(
                r#"<c r="{}{start}" t="inlineStr"><is><t>{}</t></is></c>"#,
                column(i + 1),
                literal(name)
            ));
        }
        self.body.push_str("</row>");
        for row in table.rows.iter().skip(usize::from(header)) {
            self.row += 1;
            let n = self.row;
            self.body.push_str(&format!(r#"<row r="{n}">"#));
            for (i, value) in table.values(row).into_iter().enumerate() {
                let Some(v) = value else {
                    continue;
                };
                if v.encode_utf16().count() > 32767 {
                    return Err("Una cella supera il limite di Excel.".into());
                }
                let c = column(i + 1);
                if let Some(num) = number(v).filter(|_| !ids[i]) {
                    self.body.push_str(&format!(
                        r#"<c r="{c}{n}" s="{}" t="n"><v>{}</v></c>"#,
                        num.format, num.value
                    ));
                } else {
                    self.body.push_str(&format!(r#"<c r="{c}{n}" t="inlineStr"><is><t xml:space="preserve">{}</t></is></c>"#,literal(v)));
                }
            }
            self.body.push_str("</row>");
        }
        self.ranges
            .push((format!("A{start}:{}{}", column(count), self.row), names));
        self.row += 1;
        Ok(())
    }

    pub(super) fn write(&self, p: &mut Parts, ns: &str) -> Result<()> {
        let mut refs = String::new();
        let mut links = String::new();
        for (i, (range, headers)) in self.ranges.iter().enumerate() {
            let id = i + 1;
            let columns = headers
                .iter()
                .enumerate()
                .map(|(n, name)| {
                    format!(
                        r#"<tableColumn id="{}" name="{}"/>"#,
                        n + 1,
                        literal(name).replace('"', "&quot;")
                    )
                })
                .collect::<String>();
            p.xml(&format!("xl/tables/table{id}.xml"),"spreadsheetml.table",&format!(r#"<table xmlns="{ns}" id="{id}" name="Dati_{id}" displayName="Dati_{id}" ref="{range}" totalsRowShown="0"><autoFilter ref="{range}"/><tableColumns count="{}">{columns}</tableColumns><tableStyleInfo name="TableStyleMedium2" showFirstColumn="0" showLastColumn="0" showRowStripes="1" showColumnStripes="0"/></table>"#,headers.len()))?;
            refs.push_str(&format!(r#"<tablePart r:id="rId{id}"/>"#));
            links.push_str(&rel(id, "table", &format!("../tables/table{id}.xml")));
        }
        p.rels("xl/worksheets/_rels/sheet3.xml.rels", &links)?;
        p.xml("xl/styles.xml", "spreadsheetml.styles", &styles(ns))?;
        p.xml("xl/worksheets/sheet3.xml","spreadsheetml.worksheet",&format!(r#"<worksheet xmlns="{ns}" xmlns:r="{OFFICE}"><cols><col min="1" max="{}" width="24" customWidth="1"/></cols><sheetData>{}</sheetData><tableParts count="{}">{refs}</tableParts></worksheet>"#,self.columns,self.body,self.ranges.len()))
    }
}

#[test]
fn importi_e_codici() {
    assert_eq!(literal("è_x0041_&B"), "è_x005F_x0041_&amp;B");
    for (s, value) in [
        ("€ 1.234,56", "1234.56"),
        ("1,234.50", "1234.50"),
        ("-20,50 €", "-20.50"),
        ("0,25%", "0.0025"),
        ("22%", "0.22"),
        ("12,5%", "0.125"),
        ("(3,00)", "-3.00"),
        ("12", "12"),
        ("1.234.567", "1234567"),
        ("3 456,80", "3456.80"),
    ] {
        assert_eq!(number(s).unwrap().value, value, "{s}");
    }
    for s in [
        "00012",
        "+391234",
        "3/12/2024",
        "=1+1",
        "-2+2",
        "04321",
        "000,5",
        "1.000",
        "2,000",
        "1.2.3",
        "1,2345678",
        "12 34",
        "1€%",
        "1234567890123456",
        "--23",
        "12 345 67",
        "0.5.0",
        "1,2.0",
    ] {
        assert!(number(s).is_none(), "{s}");
    }
}
