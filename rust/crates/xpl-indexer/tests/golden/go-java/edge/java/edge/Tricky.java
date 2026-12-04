package /* inline */ edge // trailing
    . tricky ;

import java.util.*;import java.util.function.*;

public class Tricky { String s = "package not.this;"; char q = '"'; String t = "a\"b // not a comment"; /* package nor.this; */
    static <T extends Number & Comparable<T>> T max(Collection<? extends T> c) { return null; }
    @SafeVarargs static <T> List<T> listOf(T... xs) { return Arrays.asList(xs); }
    int a, b[], c = 3; final int d; { d = a + b.length + c; }
    Tricky self() { return this; }
    Tricky other;
    void chain() {
        self().self().other.self().chain();
        this.other.other.a = 1;
        other.b[0] = 2;
        Tricky.max(null).intValue();
        listOf(1, 2).get(0).intValue();
        new Tricky().self().a++;
        new Tricky() { void anonymous() { chain(); } }.chain();
        Optional.ofNullable(other).map(Tricky::self).map(t -> t.other).ifPresent(t -> t.chain());
        BiFunction<Tricky, Integer, Tricky> f = (x, y) -> { x.a = y; return x.self(); };
        f.apply(this, 1).chain();
        Function<Integer, Function<Integer, Integer>> curried = x -> y -> x + y + a;
        a = b[0] = c;
        a += 1; a -= 1; a *= 2; a++; --a;
        this.a = this.c;
        (other).a = (c);
        other.other.other.c = other.a;
        int local = a; local = 2; local++;
        String str = String.valueOf(local).trim().toUpperCase();
        System.out.println(str);
        java.util.List<java.lang.String> fq = new java.util.ArrayList<>();
        fq.add(java.lang.String.valueOf(1));
        Map.Entry<String, Integer> entry = Map.entry("k", 1);
        entry.getKey().length();
        var v = entry;
        v.getValue();
        Object[] arr = { this, other };
        ((Tricky) arr[0]).chain();
        int ternary = a > 0 ? other.a : this.self().a;
        for (Map.Entry<String, List<Tricky>> e : new HashMap<String, List<Tricky>>().entrySet())
            for (Tricky t : e.getValue()) t.chain();
        try { chain(); } catch (final Exception ex) { ex.getMessage(); throw ex; }
        Runnable r = () -> chain(); r.run();
        Thread th = new Thread(this::chain); th.start();
        super.toString();
        Tricky.super.hashCode();
    }
    interface WithGeneric<A, B extends List<A>> { <C> B convert(A a, C c); }
    static abstract class Impl implements WithGeneric<String, ArrayList<String>> {
        public <C> ArrayList<String> convert(String a, C c) { return new ArrayList<>(List.of(a)); }
        abstract void todo();
    }
    @FunctionalInterface @interface Meta { Class<?>[] value() default {}; }
    @Meta({Tricky.class, Impl.class}) static final class Annotated extends Impl { void todo() { convert("a", 1).size(); } }
    sealed interface Expr permits Num, Add {}
    record Num(int n) implements Expr {}
    record Add(Expr l, Expr r) implements Expr {}
    static int eval(Expr e) {
        return switch (e) {
            case Num n -> n.n();
            case Add(Expr l, Expr r) -> eval(l) + eval(r);
        };
    }
}
