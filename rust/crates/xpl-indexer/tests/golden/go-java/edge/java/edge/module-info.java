module edge.module {
    requires java.base;
    requires transitive java.sql;
    exports edge;
    opens edge.inner to java.base;
    uses edge.Shapes;
    provides java.lang.Runnable with edge.Runner;
}
