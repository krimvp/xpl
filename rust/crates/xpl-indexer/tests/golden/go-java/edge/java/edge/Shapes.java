/* package wrong.one; */
// package wrong.two;
package edge . shapes
    ;

import java.util.*;
import java.util.function.Function;
import java.util.function.BiFunction;
import static java.lang.Math.max;
import static java.util.Collections.*;
import edge.inner.Outer;
import edge.inner.Outer.Inner;
import edge.inner.Outer.Inner.Deep;
import static edge.inner.Outer.CONSTANT;
import static edge.inner.Outer.helper;
import edge.inner.*;

/** A sealed hierarchy. */
public sealed interface Shapes permits Shapes.Circle, Shapes.Square, Shapes.Other {

    double PI = 3.14159, TAU = 2 * PI;
    String NAME = "shapes";

    double area();

    default String describe() {
        return NAME + ":" + area() + helper(CONSTANT);
    }

    static Shapes unit() {
        return new Circle(1);
    }

    private double secret() { return max(1, 2); }

    record Circle(double radius) implements Shapes {
        public Circle {
            if (radius < 0) throw new IllegalArgumentException("r");
        }

        Circle(int r, int unused) { this((double) r); }

        @Override
        public double area() { return PI * radius * radius; }

        static Circle of(double r) { return new Circle(r); }
    }

    record Square(double side, String label) implements Shapes, Comparable<Square> {
        static int count;
        public double area() { return side * side; }
        public int compareTo(Square other) { return Double.compare(side, other.side); }
        public String label() { return label.trim(); }
    }

    non-sealed class Other implements Shapes {
        private final List<Shapes> parts = new ArrayList<>();
        public double area() {
            double total = 0;
            for (Shapes part : parts) total += part.area();
            return total;
        }
        void add(Shapes s) { parts.add(s); this.parts.size(); }
    }

    final class Empty {}

    enum Kind implements Function<Double, Shapes> {
        CIRCLE("c") {
            @Override public Shapes apply(Double d) { return new Circle(d); }
            void extra() { helperInEnum(); }
        },
        SQUARE("s") {
            public Shapes apply(Double d) { return new Square(d, code); }
        },
        NONE;

        final String code;
        static final Map<String, Kind> BY_CODE = new HashMap<>();

        static {
            for (Kind k : values()) BY_CODE.put(k.code, k);
        }

        Kind() { this("?"); }
        Kind(String code) { this.code = code; }

        public Shapes apply(Double d) { return null; }
        void helperInEnum() { Kind.valueOf("NONE").apply(1.0); }
    }

    @interface Marker {
        String value() default "";
        int[] sizes() default {1, 2};
        Kind kind() default Kind.NONE;
        int LIMIT = 3;
        class Holder { int held; }
    }
}
