//! café 😀
pub struct Größe { 値: u32 }
impl Größe { pub fn méthode(&self, s: &str) -> String { let t = "日本語😀"; format!("{s}{t}") } }
fn main() { let g = Größe { 値: 1 }; println!("{}", g.méthode("é")); }
