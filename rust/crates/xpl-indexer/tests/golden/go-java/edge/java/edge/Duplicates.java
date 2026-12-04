package edge;

public class Duplicates {
    int x;
    int x;
    void m() {}
    void m() {}
    void m(int a) {}
    void m(String a) {}
    Duplicates() {}
    Duplicates(int a) {}
    Duplicates(int a) {}
    class Twin {}
    class Twin { int inTwin; }
    interface Twin {}
    enum E { A, A, B }
    void locals() {
        class L {}
        { class L { void inner() {} } }
        Runnable a = new Runnable() { public void run() {} };
        Runnable b = new Runnable() { public void run() {} };
    }
    void locals() {
        class L {}
    }
}

class Duplicates {
    int y;
}

interface Duplicates {}
