mod b;
use crate::b::Thing;
use self::b::Thing as T2;
use super::b::Thing as T3;

struct Local { thing: Thing }
impl Local {
    fn go(&self) {
        self.thing.poke();
        let t: Thing = todo();
        t.poke();
    }
}
