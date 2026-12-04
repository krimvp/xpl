import httpx
import requests

BASE = "http://localhost:8000"


def get_user(uid):
    return requests.get(f"/api/users/{uid}")


def post_user(uid):
    return requests.post("/api/users/%d" % uid)


def list_users(session):
    return session.get("/api/users/")


def item(i, api_client):
    api_client.request("PUT", "/v1/items/{}/tags".format(i))
    return httpx.get(BASE + "/v1/items/" + str(i))


def create(client):
    return client.post(f"{BASE}/v1/items")


def deep():
    return httpx.request(method="GET", url="/v1/items/nested/deep")


def static():
    return requests.get("/static/css/site.css")


def spa():
    return requests.get("/anything/at/all")


def outside():
    return requests.get("https://pypi.org/simple")
