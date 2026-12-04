package edge;

import java.util.List

public class SyntaxError {
    int ok = 1;

    void before() { ok++; }

    void broken( {
        int x = ;
        List<String> l = new ArrayList<(;
    }

    class Half {
        int a
        void m() { a = 1 }

    void after() { before(); ok = 2; }

    int trailing =
}

class AfterError { void still() {} 
