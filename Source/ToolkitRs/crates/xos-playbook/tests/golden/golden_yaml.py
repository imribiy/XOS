import json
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

src, dst = sys.argv[1], sys.argv[2]
with open(src, "r", encoding="utf-8-sig", newline=None) as handle:
    doc = yaml.load(handle, Loader=StrLoader)

actions = doc["actions"]
with open(dst, "w", encoding="utf-8", newline="\n") as out:
    json.dump(actions, out, ensure_ascii=False, indent=1, sort_keys=True)
    out.write("\n")
print(len(actions))
