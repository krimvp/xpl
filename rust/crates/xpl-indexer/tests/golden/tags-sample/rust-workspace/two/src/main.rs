use one_crate::api::Client;
use one_crate::api::connect;
use one_crate::top;
use one_crate;
use two::helper::help;
use crate::helper::help as h;
mod helper;

struct App { client: Client }
impl App {
    fn run(&self) {
        self.client.call();
        let c: Client = todo();
        c.call();
    }
}
fn main() {}
