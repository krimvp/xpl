package edge;

import java.util.List;

/** Größe: 日本語 😀 in a comment. */
public class Unicode {
    String größe = "ünï 😀"; int nach = größe.length();
    static final String 日本語 = "𝒳"; static String danach = 日本語 + "x";
    char c = '日'; String s = "😀"; int after = s.length();

    /* 😀😀 */ void erhöhe(int δ) { nach += δ; this.größe = "é😀"; erhöhe(δ); }

    String Ωmega(String 名前) {
        String t = "😀 before"; String u = t + 名前; erhöhe(u.length());
        return /* ß */ u /* 😀 */ + Ωmega("再帰") + List.of("😀").size();
    }

    class Ünïcode { int 値; void 設定(int v) { 値 = v; Unicode.this.nach = v; } }

    enum Farbe { RÖT, GRÜN; Farbe nächste() { return this == RÖT ? GRÜN : RÖT; } }

    String block = """
        text block 😀 with "quotes" and
        package fake.name;
        class NotAClass {}
        """; int afterBlock = block.length();
}
