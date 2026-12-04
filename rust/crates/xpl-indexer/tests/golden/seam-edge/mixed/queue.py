class Queue:
    def __init__(self):
        self.items = []

    def push(self, x):
        self.items.append(x)

    def pop(self):
        return self.items.pop()


def helper():
    return Queue().pop()


def only_python():
    return 1


def drain(queue):
    queue.pop()
    queue.push(1)
    return helper()
