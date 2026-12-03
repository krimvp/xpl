// Unicode before code on the same line: é, 日本語, 😀 (outside the BMP), 👩‍💻 (joined), ñ.
export const café = "naïve"; export function größe(): number { return café.length; }
export const 名前 = "日本語"; export function 計算(値: number): number { return 値 * größe(); }
const emoji = "😀🎉"; export function afterEmoji(): string { return emoji + 名前; }
/* 🚀 👩‍💻 */ export const rocket = (): string => afterEmoji() + String(計算(2));
export class Größe { ärger = "ß"; länge(): number { return this.ärger.length + größe(); } }
export const mixed = { "ключ": 1, "キー": 2, "🔑": 3 }; export function lookup(k: keyof typeof mixed) { return mixed[k]; }
export function callAll(): string { /* 😀😀😀 */ const g = new Größe(); return rocket() + g.länge() + lookup("🔑"); }
const lineSeparator /*   */ = "a\u2028b"; export function afterSeparator(): string { return callAll(); }
