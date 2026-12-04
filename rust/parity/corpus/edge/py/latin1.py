# Latin-1 bytes follow, not UTF-8: café naïve
def after_latin1():
    return 1


def uses_latin1():
    s = 'üß'; return after_latin1()
