class Größe:
    def maß(self):
        return 1


def miss(größe):
    return größe.maß()


def typed(wert: Größe):
    return wert.maß()
