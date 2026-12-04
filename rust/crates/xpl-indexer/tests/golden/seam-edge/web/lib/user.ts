import { connect } from "./clash1";
import Thing, { fa as alias } from "@lib/index";
import { missing } from "./clash2";

export function viaImport(client): void {
  client.send("x");
  client.close();
  client.flush();
}

export function viaType(): void {
  const client = connect();
  client.send("typed");
  alias();
  new Thing(undefined as any).area();
  missing();
}

export function builtin(map, promise): void {
  map.get("a");
  Promise.resolve(1);
  Object.keys({});
  sender.send("unknown");
}
