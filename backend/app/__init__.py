"""每日书单后端。

版本号只在这里定义一处：
- `pyproject.toml` 通过 `dynamic = ["version"]` 从这里读
- `cli.py` 的 `version` 子命令和 FastAPI 的 `/api/docs` 也读这里
改版本只需要改这一个常量。
"""

__version__ = "2.1.2"
