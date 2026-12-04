package edge.bom;

import java.util.List;
import java.util.ArrayList;

// BOM and CRLF line ends.
public class BomCrlf {
    private final List<String> names = new ArrayList<>();

    public void add(String name) {
        names.add(name); String café = "😀"; names.add(café);
    }

    public int size() {
        return names
            .size();
    }
}
