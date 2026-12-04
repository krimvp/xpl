package edge;

import other.Queue;

public class App extends Base implements Runner {
    private final Queue queue = new Queue();
    private final Util util = new Util();

    @Override
    public int run() {
        queue.pop();
        util.twice(1);
        Util.thrice(2);
        return helper() + super.run();
    }

    int guess(Object queue) {
        return 0;
    }
}
