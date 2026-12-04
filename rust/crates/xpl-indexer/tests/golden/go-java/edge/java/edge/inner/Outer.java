package edge.inner;

import java.io.Closeable;
import java.io.IOException;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.function.Supplier;

@SuppressWarnings({"unchecked", "rawtypes"})
public abstract class Outer<T extends Comparable<? super T>, U> extends Base<T> implements Closeable, Supplier<U> {
    public static final String CONSTANT = "c";
    private static int counter = 0, other;
    protected T value;
    private final List<? extends T> wild = new ArrayList<>();
    private Map<String, List<Map.Entry<T, U>>> nested;
    int[] numbers = {1, 2}, more[];
    Inner inner = new Inner();
    Outer<T, U>.Inner qualified;
    java.util.Date date;
    volatile transient boolean flag;

    static { counter = 1; }

    { other = 2; }

    public Outer() { this(null); }

    protected Outer(T value) {
        super(value);
        this.value = value;
        counter++;
    }

    <V> Outer(T value, V extra) throws IOException { this(value); }

    public static String helper(String s) { return s + counter; }
    public static String helper(String s, int n) { return helper(s) + n; }
    public static String helper(int n) { return helper("", n); }
    public static <X> X helper(X x, Supplier<? extends X> fallback) { return x != null ? x : fallback.get(); }

    public abstract U get();

    @Override
    public void close() throws IOException {
        inner.touch();
        this.inner.touch();
        Outer.this.inner.deep.go();
        super.close();
        qualified.deep.go();
        date.getTime();
    }

    @Deprecated
    protected final synchronized <R extends T> R generic(R r, List<? super R> sink, T... rest) {
        sink.add(r);
        return r;
    }

    native void nativeMethod();

    public class Inner {
        Deep deep = new Deep();
        int field;

        void touch() {
            field++;
            value = null;
            Outer.this.value = null;
            counter += field;
            deep.go();
            new Deep().go();
            Outer.helper("x");
        }

        public class Deep {
            void go() { touch(); Inner.this.touch(); }

            class Deeper {
                class Deepest { void bottom() { go(); } }
            }
        }
    }

    static class Nested<T> {
        T item;
        static class Nested { int same; }
        void use(Outer<?, ?> o) { o.inner.touch(); item.hashCode(); }
    }

    interface Callback { void call(int code); default void twice(int c) { call(c); call(c); } }

    private enum State { ON, OFF; State flip() { return this == ON ? OFF : ON; } }

    void locals() throws Exception {
        class Local implements Callback {
            int seen;
            public void call(int code) { seen = code; }
        }
        Local l = new Local();
        l.call(1);
        l.seen = 2;
        Callback anon = new Callback() {
            int hits;
            @Override public void call(int code) { hits += code; helperInAnon(); }
            void helperInAnon() {}
        };
        anon.twice(3);
        Callback lambda = code -> counter += code;
        Callback block = (int code) -> { int local = code; counter = local; };
        Supplier<Outer<T, U>> ref = () -> this;
        Runnable r = Outer::new;
        Supplier<String> m = this::toString;
        java.util.function.Function<String, String> stat = Outer::helper;
        record Point(int x, int y) { int sum() { return x + y; } }
        Point p = new Point(1, 2);
        p.sum();
        p.x();
        enum LocalEnum { A, B }
        interface LocalIface { void run(); }
        var inferred = new ArrayList<Inner>();
        inferred.add(inner);
        for (Inner each : inferred) each.touch();
        for (int i = 0, j = 1; i < j; i++) { numbers[i] = j; }
        try (Closeable c = this; var d = ref.get()) {
            c.close();
            d.close();
        } catch (IOException | RuntimeException e) {
            e.printStackTrace();
        } finally {
            State s = State.ON.flip();
            s.flip();
        }
        Object o = value;
        if (o instanceof Inner in && in.field > 0) in.touch();
        String text = switch (State.ON) {
            case ON -> "on";
            case OFF -> { yield "off"; }
        };
        text.length();
        int[][] grid = new int[2][3];
        grid[0][1] = grid.length;
        List<String>[] arrays = new List[1];
        arrays[0].add(text);
        ((Inner) o).touch();
        (inner).touch();
        this.<String>helper2("x").length();
        new Outer.Nested<String>().item.length();
        new Nested.Nested().same++;
        Outer.Nested.Nested nn = null;
        nn.same = 1;
        label:
        while (true) { break label; }
        assert counter > 0 : "msg";
        synchronized (this) { flag = !flag; }
        throw new IllegalStateException(helper("x", 1));
    }

    <S> S helper2(S s) { return s; }
}

class Base<T> {
    T base;
    Base(T t) { base = t; }
    void close() throws IOException {}
}

class Second extends Outer<String, Integer> {
    Second() { super("s"); }
    public Integer get() { return value.length() + base.length(); }
    @Override void locals() { super.inner.touch(); }
}

interface Mixed extends Outer.Callback, Comparable<Mixed>, java.io.Serializable {}
