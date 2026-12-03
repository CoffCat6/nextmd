#!/usr/bin/env python3
"""重新生成 crates/nmd-core/tests/spec/data.rs 中的 CommonMark 用例表。

用法:
    python3 scripts/gen-spec-cases.py                 # 从 spec.commonmark.org 下载
    python3 scripts/gen-spec-cases.py path/spec.json  # 用本地副本（离线可用）

只替换 CASES 数组，保留其后的 DEVIATIONS / CATEGORY_COUNTS。
修好一类偏差后重跑测试，把失败信息里「已通过」的用例号从 DEVIATIONS 删掉，
再同步 CATEGORY_COUNTS，即可让看板数字下降。
"""

import json
import sys
import urllib.request
from pathlib import Path

SPEC_URL = "https://spec.commonmark.org/0.31.2/spec.json"
OUT = Path(__file__).resolve().parent.parent / "crates" / "nmd-core" / "tests" / "spec" / "data.rs"
ANCHOR = "pub static CASES: &[(u32, &str, &str)] = &["


def load(source):
    if source:
        return json.loads(Path(source).read_text(encoding="utf-8"))
    with urllib.request.urlopen(SPEC_URL, timeout=30) as resp:
        return json.loads(resp.read().decode("utf-8"))


def render(examples):
    lines = [ANCHOR]
    for item in examples:
        section = json.dumps(item["section"], ensure_ascii=False)
        markdown = json.dumps(item["markdown"], ensure_ascii=False)
        lines.append("    (%d, %s, %s)," % (item["example"], section, markdown))
    lines.append("];")
    return lines


def main():
    examples = load(sys.argv[1] if len(sys.argv) > 1 else "")
    text = OUT.read_text(encoding="utf-8").splitlines()

    start = next((i for i, line in enumerate(text) if line.startswith(ANCHOR)), None)
    if start is None:
        print("找不到 CASES 数组锚点: " + ANCHOR, file=sys.stderr)
        return 1
    end = next((i for i in range(start, len(text)) if text[i].rstrip() == "];"), None)
    if end is None:
        print("找不到 CASES 数组结尾", file=sys.stderr)
        return 1

    merged = text[:start] + render(examples) + text[end + 1 :]
    OUT.write_text("\n".join(merged) + "\n", encoding="utf-8")
    print("已写入 %d 条用例 -> %s" % (len(examples), OUT))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
