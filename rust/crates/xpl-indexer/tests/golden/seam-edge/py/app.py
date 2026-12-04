from flask import Blueprint, Flask

API = "/api"
app = Flask(__name__)
bp = Blueprint("users", __name__, url_prefix="/users")
plain = Blueprint("plain", __name__)


@bp.route("/<int:user_id>", methods=["GET", "POST"])
def user(user_id):
    return {}


@bp.route("/")
def users():
    return []


@plain.route("/static/<path:rest>", methods=METHODS)
def static(rest):
    return rest


@app.get("/health")
def health():
    return "ok"


@app.route(API + "/version")
def version():
    import requests

    return requests.get("/health").text


app.register_blueprint(bp, url_prefix=API)
app.register_blueprint(plain)
