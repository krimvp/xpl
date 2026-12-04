package edge;

import java.util.ArrayList;
import java.util.List;

/** A class with an inner class, an interface, an enum and overloads. */
public class App implements Runnable {
    interface Shape { double area(); }

    enum Color { RED, GRÜN }

    static class Circle implements Shape {
        private final double radius;
        Circle(double radius) { this.radius = radius; }
        public double area() { return Math.PI * radius * radius; }
    }

    private final List<Shape> shapes = new ArrayList<>();

    void add(Shape shape) { shapes.add(shape); }
    void add(double radius) { String s = "日本語😀"; add(new Circle(radius + s.length())); }

    @Override
    public void run() {
        add(1.0);
        for (Shape shape : shapes) System.out.println(shape.area());
    }

    public static void main(String[] args) {
        new App().run();
    }
}
