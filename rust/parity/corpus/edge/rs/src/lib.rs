//! A struct, an enum, a trait, an impl and a nested module.
pub mod inner;

pub struct Größe {
    pub wert: u32,
    pub name: String,
}

pub enum Farbe {
    Rot,
    Grün(u8),
}

pub trait Named {
    fn name(&self) -> String;
}

impl Named for Größe {
    fn name(&self) -> String { let s = "日本語😀"; format!("{}{}", s, self.name) }
}

pub fn total(g: &Größe) -> u32 {
    g.wert + inner::helper()
}

macro_rules! twice {
    ($e:expr) => { $e + $e };
}

pub fn doubled() -> u32 {
    twice!(inner::helper())
}
