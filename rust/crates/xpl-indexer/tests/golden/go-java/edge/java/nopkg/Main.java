import java.util.List;

public class Main {
    public static void main(String[] args) {
        Helper h = new Helper();
        h.help(List.of(args));
        Main.main(null);
    }
}

class Helper {
    void help(List<String> xs) { xs.size(); }
}
