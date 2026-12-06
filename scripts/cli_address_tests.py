"""Addresses the CLI prints work as addresses.

On an MBR disk, a GPT disk, an APFS container, a folder and a ZIP archive,
every `path` that `volumes`, `ls`, `tree` and `find` print is read back with
`stat` to the same node, and an entry's `path` is its directory's address, `/`
and its name. The volume segment takes its other spellings, and the old forms
(`part:N`, a logical source's root entry, a path below a container) are
refused with the address they meant.
"""
import zipfile

from cli_support import REPOSITORY, request

EWF = REPOSITORY / "src-tauri" / "vendor" / "ewf" / "tests" / "data"
APFS = REPOSITORY / "src-tauri" / "vendor" / "apfs" / "tests" / "data" / "basic.apfs"


def logical_sources(root):
    """A folder and a ZIP archive, each with a nested file."""
    folder = root / "folder-evidence"
    (folder / "nested").mkdir(parents=True)
    (folder / "a.txt").write_bytes(b"alpha\n")
    (folder / "nested" / "b.txt").write_bytes(b"beta\n")
    archive = root / "evidence.zip"
    with zipfile.ZipFile(archive, "w") as zipped:
        zipped.writestr("top.txt", "top\n")
        zipped.writestr("docs/readme.txt", "zip\n")
    return folder, archive


def entries(page):
    return page.get("items", [])


def test_addresses(cli, root):
    folder, archive = logical_sources(root)
    sources = {
        "mbr": EWF / "imageformat_mmls_1.E01",
        "gpt": EWF / "gpt_130_partitions.E01",
        "apfs": APFS,
        "folder": folder,
        "zip": archive,
    }
    case = root / "case"
    cli.run("case", "new", case, "--name", "Addresses")
    scope = ("-C", case)
    cli.results([request(f"add-{alias}", "evidence", "add", path, "--as", alias)
                 for alias, path in sources.items()] + [request("wait", "tasks", "wait")], *scope)

    # The volume table and the evidence roots.
    first = cli.results(
        [request(f"volumes-{alias}", "volumes", alias) for alias in sources]
        + [request(f"root-{alias}", "ls", f"/{alias}", "--all") for alias in sources],
        *scope)
    printed = {}  # address -> node id, or None where the result names no node

    def listed(page):
        for item in entries(page):
            assert item["path"] == f"{page['path']}/{item['name']}", (page["path"], item)
            printed[item["path"]] = item["id"]

    for alias in sources:
        listed(first[f"root-{alias}"])
        for volume in entries(first[f"volumes-{alias}"]):
            printed.setdefault(volume["path"], None)
    # Disks list their volumes as p<N>; a folder and an archive list their files.
    assert [item["name"] for item in entries(first["root-mbr"])][:2] == ["p0", "p1"], first["root-mbr"]
    assert sorted(item["name"] for item in entries(first["root-folder"])) == ["a.txt", "nested"], first["root-folder"]
    assert sorted(item["name"] for item in entries(first["root-zip"])) == ["docs", "top.txt"], first["root-zip"]
    apfs = {item["path"]: item for item in entries(first["volumes-apfs"])}
    assert apfs["/apfs/p0"]["holds"] == ["/apfs/p1", "/apfs/p2", "/apfs/p3"], apfs
    assert [apfs[path]["in"] for path in ("/apfs/p1", "/apfs/p2", "/apfs/p3")] == ["/apfs/p0"] * 3, apfs

    # Below every browsable root entry (a locked APFS volume is not): one level
    # listed and a short walk, and every file the name index holds (the GPT
    # fixture's partitions hold no file system to index).
    locked = {volume["path"] for alias in sources for volume in entries(first[f"volumes-{alias}"])
              if (volume.get("encryption") or {}).get("state") == "locked"}
    assert locked == {"/apfs/p2"}, locked
    browsable = [item["path"] for alias in sources for item in entries(first[f"root-{alias}"])
                 if item["kind"] == "dir" and item["path"] not in locked]
    indexed = [alias for alias in sources if alias != "gpt"]
    second = cli.results(
        [request(f"ls {path}", "ls", path, "--all") for path in browsable]
        + [request(f"tree {path}", "tree", path, "--depth", "3", "--limit", "200") for path in browsable]
        + [request(f"find {alias}", "find", "*", "--under", f"/{alias}", "--limit", "200") for alias in indexed],
        *scope, jobs=4)
    for key, result in second.items():
        if key.startswith("ls "):
            listed(result)
        else:
            for item in entries(result):
                printed[item["path"]] = item["id"]
    for alias, files in {"folder": {"/folder/a.txt", "/folder/nested/b.txt"},
                         "zip": {"/zip/top.txt", "/zip/docs/readme.txt"}}.items():
        found = {item["path"] for item in entries(second[f"find {alias}"])}
        assert files <= found, found

    # Every printed address names the node it was printed for.
    addresses = sorted(printed)
    stats = cli.results([request(address, "stat", address) for address in addresses], *scope, jobs=4)
    for address in addresses:
        assert stats[address]["path"] == address, (address, stats[address])
        if printed[address] is not None:
            assert stats[address]["id"] == printed[address], (address, stats[address], printed[address])

    # Other spellings of the volume segment, and the forms that are refused.
    third = cli.results([
        request("upper", "stat", "/mbr/P1"),
        request("chinese", "stat", "/mbr/分区1"),
        request("spaced", "stat", "/mbr/分区 1"),
    ], *scope)
    assert {third[key]["path"] for key in third} == {"/mbr/p1"}, third
    _, rows = cli.batch([
        request("id", "stat", "/mbr/part:1"),
        request("logical-root", "stat", "/folder/folder:/a.txt"),
        request("container", "stat", "/apfs/p0/missing"),
        request("number", "stat", "/mbr/p9"),
        request("typo", "stat", "/folder/nested/c.txt"),
        request("locked", "stat", "/apfs/p2/x"),
    ], *scope, expected=1)
    errors = {row["id"]: row["error"] for row in rows}
    assert {error["code"] for key, error in errors.items() if key != "locked"} == {"notFound"}, errors
    assert "unlock /apfs/p2" in errors["locked"]["message"], errors["locked"]
    assert errors["id"]["details"]["suggested"] == ["/mbr/p1"], errors["id"]
    assert errors["logical-root"]["details"]["suggested"] == ["/folder/a.txt"], errors["logical-root"]
    assert errors["container"]["details"]["holds"] == ["/apfs/p1", "/apfs/p2", "/apfs/p3"], errors["container"]
    assert "/mbr/p1" in [volume["path"] for volume in errors["number"]["details"]["volumes"]], errors["number"]
    assert errors["typo"]["details"]["similar"] == ["b.txt"], errors["typo"]
    cli.run("case", "rm", case, "-y")
    print(f"CLI address tests passed: {len(addresses)} printed addresses read back on MBR, GPT, APFS, folder and "
          "ZIP evidence; listed paths are their directory and name; other spellings and refused forms")
