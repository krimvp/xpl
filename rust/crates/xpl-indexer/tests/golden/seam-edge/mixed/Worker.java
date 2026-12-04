package mixed;

public class Worker {
    private final Queue queue = Queue.create();

    public int drain(Queue other) {
        other.push(1);
        queue.push(2);
        return this.queue.pop() + helper();
    }

    private int helper() {
        return 0;
    }
}
