import json
import os
import sys

import yaml


class StrLoader(yaml.SafeLoader):
    pass


StrLoader.yaml_implicit_resolvers = {}


def tagged(loader, suffix, node):
    if isinstance(node, yaml.MappingNode):
        fields = {}
        for key_node, value_node in node.value:
            fields[loader.construct_scalar(key_node)] = loader.construct_scalar(value_node)
    else:
        fields = {}
    return {"tag": suffix.rstrip(":"), "fields": fields}


StrLoader.add_multi_constructor("!", tagged)


def expand(path, config_root, seen):
    full = os.path.abspath(path)
    key = os.path.normcase(full)
    if key in seen:
        raise RuntimeError(f"cyclic !task include: {full}")
    seen.add(key)
    try:
        with open(full, "r", encoding="utf-8-sig", newline=None) as handle:
            doc = yaml.load(handle, Loader=StrLoader)
        out = []
        for item in doc["actions"]:
            if item["tag"] == "task":
                rel = item["fields"]["path"].replace("/", os.sep).replace("\\", os.sep)
                out.extend(expand(os.path.join(config_root, rel), config_root, seen))
            else:
                out.append(item)
        return out
    finally:
        seen.remove(key)


src, dst = sys.argv[1], sys.argv[2]
actions = expand(src, os.path.dirname(os.path.abspath(src)), set())
with open(dst, "w", encoding="utf-8", newline="\n") as out:
    json.dump(actions, out, ensure_ascii=False, indent=1, sort_keys=True)
    out.write("\n")
print(len(actions))
