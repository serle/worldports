//! run: `quotes.save` is declared twice
mod a { worldports::sites! { quotes.save: fs.sync_all } }
mod b { worldports::sites! { quotes.save: fs.sync_data } }
fn main() { println!("{}", worldports::Sites::linked().len()); }
