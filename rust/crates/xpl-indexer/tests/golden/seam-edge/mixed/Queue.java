package mixed;

public class Queue {
    private int size;

    public void push(int x) {
        size++;
    }

    public int pop() {
        return size--;
    }

    public static Queue create() {
        return new Queue();
    }
}
