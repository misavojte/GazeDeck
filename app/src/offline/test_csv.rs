//! Test reader for the CSVs GazeDeck writes: the `csv` crate, which ends a record on a bare CR as R and pandas do, so an unquoted CR splits a row here too.

/// Every record, header included as record 0, fields unquoted.
pub(crate) fn records(text: &str) -> Vec<Vec<String>> {
    csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .from_reader(text.as_bytes())
        .records()
        .map(|r| r.unwrap().iter().map(str::to_string).collect())
        .collect()
}

/// Index of header column `name` in `recs[0]`.
pub(crate) fn col(recs: &[Vec<String>], name: &str) -> usize {
    recs[0].iter().position(|h| h == name).unwrap_or_else(|| panic!("no {name} column in {:?}", recs[0]))
}

/// Records rendered back as CSV, quoting what needs it.
pub(crate) fn render(recs: &[Vec<String>]) -> String {
    let mut w = csv::WriterBuilder::new().terminator(csv::Terminator::Any(b'\n')).from_writer(Vec::new());
    for r in recs {
        w.write_record(r).unwrap();
    }
    String::from_utf8(w.into_inner().unwrap()).unwrap()
}
