pub struct Crlf {
    field: u8,
}

impl Crlf {
    pub fn one(&self) {
        self.two();
    }
    pub fn two(&self) {}
}

fn a() {
    b();
}
fn b() {}
