import os


class Tabs:
	limit = 1

	def run(self, x):
		if x:
			self.x = x
			return os.sep
		return self.limit

	class Inner:
		def go(self):
			return Tabs().run(1)


def spaces():
    if True:
        return Tabs


def mixed():
	x = 1
        y = 2
	return x


def eight():
        a = 1
	b = 2
        return a


def	tabbed	(a,	b):	return	a	+	b


value	=	tabbed(	1,	2	)
