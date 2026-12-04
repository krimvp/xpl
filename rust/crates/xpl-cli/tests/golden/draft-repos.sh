#!/usr/bin/env bash
# Writes small made-up repositories into $1 for draft.sh: the shapes of project the fixtures do not have (a library
# with a README example, several services that share code, forwards that chain and loop, Python mixins).
set -euo pipefail
dir="${1:?usage: draft-repos.sh <directory>}"
put() { # <file>: the text on stdin
  mkdir -p "$(dirname "$dir/$1")"
  cat >"$dir/$1"
}

put lib/package.json <<'EOF'
{ "name": "kyish", "version": "1.0.0", "description": "A tiny HTTP client library", "main": "dist/index.js",
  "exports": "./dist/index.js" }
EOF
put lib/README.md <<'EOF'
# kyish

Kyish is a tiny HTTP client library for browsers and Node.

```js
import kyish from 'kyish';
const json = await kyish.get('https://example.com').json();
```
EOF
put lib/source/index.ts <<'EOF'
import { createInstance } from "./core/instance.js";
const kyish = createInstance();
export default kyish;
EOF
put lib/source/core/instance.ts <<'EOF'
import { Ky } from "./Ky.js";
import { merge } from "../utils/merge.js";

export const createInstance = (defaults?: object) => {
  const kyish = (input: string, options?: object) => Ky.create(input, merge(defaults, options));
  for (const method of ["get", "post"]) {
    (kyish as any)[method] = (input: string, options?: object) =>
      Ky.create(input, merge(options, { method }));
  }
  return kyish;
};
EOF
put lib/source/core/Ky.ts <<'EOF'
import { HTTPError } from "../errors/HTTPError.js";
import { delay } from "../utils/delay.js";
import { normalize } from "../utils/merge.js";

export class Ky {
  static create(input: string, options: object) {
    const ky = new Ky(input, options);
    const result = ky.run();
    return result;
  }

  constructor(private input: string, private options: object) {
    this.options = normalize(options);
  }

  async run(): Promise<Response> {
    for (let attempt = 0; attempt < 3; attempt++) {
      const response = await this.fetch();
      if (response.ok) {
        return response;
      } else if (response.status === 429) {
        await delay(this.backoff(attempt, response.headers.get("retry-after") ?? "1", { jitter: true, max: 1000 }));
      } else {
        throw new HTTPError(response);
      }
    }
    return this.retry();
  }

  private async fetch(): Promise<Response> {
    const request = new Request(this.input, this.options);
    console.log("fetching", request.url);
    return globalThis.fetch(request);
  }

  private backoff(attempt: number, after: string, options: { jitter: boolean; max: number }): number {
    const base = Number(after) * 1000;
    return Math.min(options.max, base * 2 ** attempt);
  }

  private async retry(): Promise<Response> {
    await delay(1000);
    return this.run();
  }
}
EOF
put lib/source/errors/HTTPError.ts <<'EOF'
export class HTTPError extends Error {
  constructor(public response: Response) {
    super(`Request failed with status ${response.status}`);
  }
}
EOF
put lib/source/utils/merge.ts <<'EOF'
export function merge(...sources: (object | undefined)[]): object {
  const out: Record<string, unknown> = {};
  for (const source of sources) {
    if (!source) continue;
    Object.assign(out, source);
  }
  return out;
}

export function normalize(options: object): object {
  return merge({ method: "GET" }, options);
}
EOF
put lib/source/utils/delay.ts <<'EOF'
export function delay(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}
EOF
put lib/source/utils/forward.ts <<'EOF'
import { normalize } from "./merge.js";

export function first(options: object) {
  return second(options);
}

export function second(options: object) {
  return third(options);
}

export function third(options: object) {
  return fourth(options);
}

export function fourth(options: object) {
  return fifth(options);
}

export function fifth(options: object) {
  const normal = normalize(options);
  const copy = normalize(normal);
  if (Object.keys(copy).length > 3) {
    return normalize({ ...copy, big: true });
  }
  return copy;
}

export function ping(n: number): number {
  return pong(n - 1);
}

export function pong(n: number): number {
  return ping(n - 1);
}
EOF
put lib/test/ky.test.ts <<'EOF'
import { Ky } from "../source/core/Ky.js";

it("creates", () => {
  Ky.create("https://example.com", {});
});
EOF

put services/go.mod <<'EOF'
module example.com/shop

go 1.22
EOF
put services/config/orders.yaml <<'EOF'
port: 8080
EOF
put services/services/orders/main.go <<'EOF'
package main

import (
	"net/http"

	"example.com/shop/internal/store"
)

func main() {
	path := "config/orders.yaml"
	s := store.Open(path)
	http.HandleFunc("/orders", func(w http.ResponseWriter, r *http.Request) {
		s.Save(r.URL.Path)
	})
	http.ListenAndServe(":8080", nil)
}
EOF
put services/services/billing/main.go <<'EOF'
package main

import (
	"database/sql"

	_ "github.com/lib/pq"

	"example.com/shop/internal/store"
)

func main() {
	db, err := sql.Open("postgres", "postgres://localhost/billing")
	if err != nil {
		panic(err)
	}
	s := store.Open("billing.yaml")
	for _, id := range []string{"a", "b"} {
		if err := charge(db, s, id); err != nil {
			s.Save(id)
			continue
		}
		s.Close()
	}
}
EOF
put services/services/billing/charge.go <<'EOF'
package main

import (
	"database/sql"

	"example.com/shop/internal/store"
)

func charge(db *sql.DB, s *store.Store, id string) error {
	_, err := db.Exec("update accounts set paid = true where id = $1", id)
	if err != nil {
		return err
	}
	s.Save(id)
	return nil
}
EOF
put services/internal/store/store.go <<'EOF'
package store

import "os"

type Store struct {
	path string
	data []byte
}

func Open(path string) *Store {
	data, _ := os.ReadFile(path)
	return &Store{path: path, data: data}
}

func (s *Store) Save(key string) {
	s.data = append(s.data, key...)
	os.WriteFile(s.path, s.data, 0o644)
}

func (s *Store) Close() {
	s.Save("closed")
}
EOF

put mixins/pyproject.toml <<'EOF'
[project]
name = "signer"
description = "Signs data with mixins"

[project.scripts]
signer = "signer.cli:main"
EOF
put mixins/signer/__init__.py <<'EOF'
from .serializer import Serializer
EOF
put mixins/signer/serializer.py <<'EOF'
import json


class Serializer:
    def dumps(self, obj):
        payload = self.dump_payload(obj)
        signed = self.sign(payload)
        return signed

    def dump_payload(self, obj):
        text = json.dumps(obj)
        return text.encode()

    def sign(self, payload):
        key = self.derive_key()
        out = payload + b"." + key
        return out

    def derive_key(self):
        secret = b"secret"
        return secret[::-1]


class TimedSerializer(Serializer):
    def sign(self, payload):
        stamp = self.timestamp()
        signed = super().sign(payload + stamp)
        return signed

    def timestamp(self):
        import time
        return str(int(time.time())).encode()


class URLSafeMixin:
    def dump_payload(self, obj):
        raw = super().dump_payload(obj)
        safe = raw.replace(b"+", b"-")
        return safe


class URLSafeTimedSerializer(URLSafeMixin, TimedSerializer):
    pass
EOF
put mixins/signer/cli.py <<'EOF'
import sys

from .serializer import URLSafeTimedSerializer


def main():
    serializer = URLSafeTimedSerializer()
    for arg in sys.argv[1:]:
        if arg.startswith("-"):
            continue
        print(serializer.dumps(arg))
EOF
