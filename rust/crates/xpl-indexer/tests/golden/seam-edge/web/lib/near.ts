// No imports: a class is only near when it is in this directory.
export function sameDirectory(base, client) {
  base.run(); // Base of a.ts
  client.close(); // Client of clash1.ts: clash2.ts has a Client too, without close
  client.send("two"); // both have it: nothing
}
