class EventBus:
    def emit(self, name):
        return name


bus = EventBus()


def helper():
    return bus.emit("help")


def templatize():
    from .star import templatize

    return templatize()
