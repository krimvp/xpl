from fastapi import APIRouter, FastAPI

app = FastAPI()
router = APIRouter(prefix="/items")
nested = APIRouter()


@router.get("/{item_id}")
async def read_item(item_id: int):
    return item_id


@router.post("")
async def create_item():
    return 1


@router.api_route("/{item_id}/tags", methods=["PUT", "delete"])
async def tag_item(item_id: int):
    return item_id


@nested.get("/deep")
async def deep():
    return 0


@app.get("/{full_path:path}")
async def spa(full_path: str):
    return full_path


router.include_router(nested, prefix="/nested")
app.include_router(router, prefix="/v1")
