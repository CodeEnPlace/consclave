use clave_lang::{Value, print, read};

#[test]
fn plain_data_round_trips_without_losing_blob_or_symbol_identity() {
    let blob = Value::Blob([0xab; 8]);
    let symbol = Value::sym(print(&blob));
    let data = Value::list([blob, symbol, Value::String("line\nbreak".into())]);
    assert_eq!(read(&print(&data)).unwrap(), data);
}
