export class Client {
  send(body: string): void {}
  close(): void {}
}

export function connect(): Client {
  return new Client();
}
