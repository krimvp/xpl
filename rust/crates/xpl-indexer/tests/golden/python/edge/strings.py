import importlib
from pkg import Job

LIMIT = 1
a: "Job" = None
b: 'Job' = None
c: """Job""" = None
d: '''Job''' = None
e: r"Job" = None
f: R'Job' = None
g: u"Job" = None
h: U"Job" = None
i: rb"Job" = None
j: f"Job" = None
k: f"{LIMIT}" = None
l: b"Job" = None
m: "Job" "Job" = None
n: Rb"Job" = None
o: "pkg.Job" = None
p: "pkg..Job" = None
q: ".Job" = None
r: "Job." = None
s: "Job\n" = None
t: "Jo\x62" = None
u: "Größe" = None
v: "𝒳.𝒴" = None
w: "9lives" = None
x: "_private.Name9" = None
y: "" = None
z: "a b" = None
aa: "Job\
" = None
importlib.import_module("pkg")
importlib.import_module('pkg.sub')
importlib.import_module("""pkg.sub""")
importlib.import_module(r"pkg.sub")
importlib.import_module(u"pkg.sub")
importlib.import_module(f"pkg.sub")
importlib.import_module("pkg.sub", package=None)
importlib.import_module("größe.modul")
importlib.import_module(".relative")
importlib.import_module("")
importlib.import_module()
importlib.import_module(# comment
    "pkg.commented")
importlib . import_module ( "pkg.spaced" )
text = f"{LIMIT} {a.b} {Job().run()} {f'{LIMIT}'} {LIMIT=}" + "LIMIT" + b"LIMIT"
template = t"{LIMIT}"
doc = """
LIMIT
"""
