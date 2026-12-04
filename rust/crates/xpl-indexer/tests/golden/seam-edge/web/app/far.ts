// Base and Client are in web/lib, another directory, and nothing here imports them: no guess.
export function elsewhere(base, client, queue) {
  base.run();
  client.close();
  queue.pop();
}
