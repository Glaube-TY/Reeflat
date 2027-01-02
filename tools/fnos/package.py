import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import tarfile
import tempfile

ROOT = Path(__file__).resolve().parents[2]
SOURCE = ROOT / "deploy/fnos"
PIN = "26c2b71a39c6dd27f466caac9798976d9e20e415e379087f7dbda6f28dd60dea"
LINUX_PIN = "f1c8579c161b4dea79cbe193343a32a52b238a77312c73ade7672880408a0269"
COMMANDS = {"main"} | {f"{stage}_{action}" for stage in ("install","upgrade","config","uninstall") for action in ("init","callback")}
FILES = {"manifest","config/privilege","config/resource","wizard/install","wizard/config","app/ui/config",
         "ICON.PNG","ICON_256.PNG","app/ui/images/icon_64.png","app/ui/images/icon_256.png"} | {"cmd/"+name for name in COMMANDS}


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def unique(pairs):
    result = dict(pairs)
    require(len(result) == len(pairs), "duplicate field")
    return result


def read(path):
    return json.loads(path.read_text(encoding="utf8"), object_pairs_hook=unique)


def elf(path):
    with path.open("rb") as stream:
        header = stream.read(64)
        require(header[:7] == b"\x7fELF\x02\x01\x01" and struct.unpack_from("<HH",header,16) in ((2,62),(3,62)), "x86_64 ELF")
        stream.seek(struct.unpack_from("<Q",header,32)[0])
        size, count = struct.unpack_from("<HH", header,54)
        require(size == 56 and 0 < count < 256, "program headers")
        program = [struct.unpack("<II6Q",stream.read(size)) for _ in range(count)]
        require(any(p[0]==1 and p[1]&1 for p in program) and all(p[0]!=3 for p in program),"interpreter")
        for kind,_,offset,_,_,length,_,_ in program:
            if kind == 2:
                stream.seek(offset)
                require(length <= 1048576 and length % 16 == 0, "dynamic section")
                for _ in range(length//16):
                    require(struct.unpack("<QQ",stream.read(16))[0] != 1, "shared library")


def script(content):
    require(content.startswith(b"#!/bin/bash\nset -eu\numask 0077\n") and b"\r" not in content, "shell encoding")
    require(not re.search(rb"(?m)(?:^|[\s;])(?:env|printenv|set -x|echo|sudo|eval)\b|/(?:var/apps|usr/local/apps|vol\d+/)|(?:password|secret|token)|\$\{?TRIM_(?:APPDEST|PKG\w+)\}?/",content.replace(b'"$TRIM_',b'"trusted_')),"unsafe shell")


def parse_manifest(content):
    return unique([tuple(map(str.strip,line.split("=",1))) for line in content.decode("utf8").splitlines() if line.strip()])


def validate(folder, app, version):
    manifest = parse_manifest((folder/"manifest").read_bytes())
    expected = dict(appname=app, version=version, platform="x86", source="thirdparty", ctl_stop="true",
                    os_min_version="1.2.1200", desktop_uidir="ui", desktop_applaunchname=app+".Application",
                    service_port="$"+"{wizard_port}",checkport="true")
    require(expected.items() <= manifest.items(), "manifest")
    require(read(folder/"config/privilege")=={"defaults":{"run-as":"package"}} and read(folder/"config/resource")=={}, "privilege")
    entry = read(folder/"app/ui/config")
    require(entry=={".url":{app+".Application":dict(title="Reeflat",type="url",icon="images/icon_{0}.png",protocol="http",
        port=manifest["service_port"],url="/",allUsers=False,control={"accessPerm":"readonly"})}},"launch")
    for name, fields in (("install",["wizard_port","wizard_access","wizard_https"]),("config",["wizard_number","wizard_route","wizard_domain"])):
        steps=read(folder/"wizard"/name)
        require(len(steps)==1 and [v["field"] for v in steps[0]["items"]]==fields,"wizard")
        require(all(item["type"] in ("text","select") for item in steps[0]["items"]),"wizard type")
    for command in COMMANDS:
        script((folder/"cmd"/command).read_bytes())
    subprocess.run(["node",ROOT/"tools/fnos/icons.mjs",folder],check=True)


def web_files(web):
    index = read(web/"inventory.json")
    require("index.html" in index, "web index")
    for name, checksum in index.items():
        valid = re.fullmatch(r"[a-zA-Z0-9_.-]+(?:/[a-zA-Z0-9_.-]+)*",name)
        require(valid and all(not p.startswith(".") for p in name.split("/")) and
                name.split("/")[0] not in {"ui","cmd","config","wizard","app"} and name.lower() not in
                {"manifest","icon.png","icon_256.png","inventory.json","reeflat-server"}, "web path")
        path = web/"Reeflat"/name
        require(path.resolve() == path and path.stat().st_size and digest(path)==checksum, "web hash")
    return index


def check_member(stream, name):
    result=hashlib.sha256()
    forbidden=re.compile(rb"(?i)(?:[a-z]:[\\/]+(?:users|documents and settings|agent[^\\/]{0,12}scratch|mycode)[\\/]|/home/[^/]+/\.cargo/|-----BEGIN (?:RSA |OPENSSH |EC )?PRIVATE KEY-----|(?:github_pat_|ghp_)[A-Za-z0-9_]{30,})")
    tail=b""
    while chunk:=stream.read(262144):
        result.update(chunk)
        segment=tail+chunk
        if re.fullmatch(r"web/nsh(?:-math)?\.[0-9a-f]{10}\.wasm",name):
            segment=segment.replace(b"/home/runner/.cargo/", b"/build/registry/")
        require(not forbidden.search(segment), "private content "+name)
        tail=segment[-256:]
    return result.hexdigest()


def contents(archive, expected):
    seen = set()
    folders = {str(parent).replace("\\","/") for name in expected for parent in Path(name).parents}
    for item in archive:
        key = item.name.removeprefix("./")
        require(key not in seen and "\\" not in key, "duplicate member")
        seen.add(key)
        if item.isdir():
            require(key in folders, "directory "+key)
        else:
            require(item.isfile() and key in expected, "member "+key)
            if key.startswith("cmd/"):
                require(item.mode == 0o755,"executable")
            with archive.extractfile(item) as stream:
                require(check_member(stream,key)==expected[key],"member hash "+key)
    require(expected.keys() <= seen, "missing member")


def package_version(app, revision):
    version=read(ROOT/"apps/ui/nsh.json")["version"]
    require(re.fullmatch(r"\d+\.\d+\.\d+",version),"version")
    if revision is None:
        return version
    require(app=="reeflatdev" and re.fullmatch(r"[1-9][0-9]*",revision),"revision")
    return f"{version}-{revision}"


def package(args):
    app=args.app
    version=package_version(app,args.revision)
    require(digest(args.fnpack)==(PIN if os.name=="nt" else LINUX_PIN),"fnpack 1.3.4")
    require(args.elf.parent.parent.name=="x86_64-unknown-linux-musl","musl target")
    elf(args.elf)
    index=web_files(args.web)
    output=args.out/f"{app}-{version}-x86.fpk"
    require(output.exists()==args.verify and not output.is_symlink() and ROOT not in output.parents,"output")
    with tempfile.TemporaryDirectory(dir=args.out) as private:
        folder=Path(private)
        for key in sorted(FILES):
            target=folder/key
            target.parent.mkdir(parents=True,exist_ok=True)
            source=SOURCE/key
            require(source.resolve()==source,"link")
            content=source.read_bytes()
            if key in ("manifest","app/ui/config"):
                content=content.replace(b"@APP@",app.encode()).replace(b"@VERSION@",version.encode())
            target.write_bytes(content)
        validate(folder,app,version)
        inner={"web/"+key:value for key,value in index.items()}
        inner.update({key[4:]:digest(folder/key) for key in FILES if key.startswith("app/")})
        inner.update({"reeflat-server":digest(args.elf),"inventory.json":digest(args.web/"inventory.json")})
        outer={key:digest(folder/key) for key in FILES if not key.startswith("app/")}
        inner.update({key:outer[key] for key in ("config/privilege","config/resource")})
        rendered=parse_manifest((folder/"manifest").read_bytes())
        final=output
        if not args.verify:
            shutil.copyfile(args.elf,folder/"app/reeflat-server")
            shutil.copyfile(args.web/"inventory.json",folder/"app/inventory.json")
            for name in index:
                target=folder/"app/web"/name
                target.parent.mkdir(parents=True,exist_ok=True)
                shutil.copyfile(args.web/"Reeflat"/name,target)
            subprocess.run([args.fnpack,"build","--nosign"],cwd=folder,check=True)
            final=folder/"checked.fpk"
            with tarfile.open(folder/(app+".fpk")) as source, tarfile.open(final,"w:gz",compresslevel=1) as archive:
                for item in source:
                    key=item.name.removeprefix("./")
                    if item.isfile():
                        item.mode=0o755 if key.startswith("cmd/") else 0o644
                        with source.extractfile(item) as stream:
                            archive.addfile(item,stream)
                    else:
                        archive.addfile(item)
        with tarfile.open(final) as archive:
            manifest=archive.extractfile("manifest").read()
            with archive.extractfile("app.tgz") as payload:
                rendered["checksum"]=hashlib.file_digest(payload,lambda: hashlib.md5(usedforsecurity=False)).hexdigest()
            require(parse_manifest(manifest)==rendered,"generated manifest")
            outer["manifest"]=hashlib.sha256(manifest).hexdigest()
            with archive.extractfile("app.tgz") as payload:
                outer["app.tgz"]=hashlib.file_digest(payload,"sha256").hexdigest()
                payload.seek(0)
                with tarfile.open(fileobj=payload) as application:
                    contents(application,inner)
            contents(archive,outer)
        if not args.verify:
            final.rename(output)
    print(json.dumps({"app":app,"version":version,"members":len(inner)+len(outer),"files":len(index),
        "webBytes":sum((args.web/"Reeflat"/name).stat().st_size for name in index),
        "inventorySha256":inner["inventory.json"],"elfBytes":args.elf.stat().st_size,"elfSha256":inner["reeflat-server"],
        "privacyHits":0,"bytes":output.stat().st_size,"sha256":digest(output)}))


if __name__=="__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("--verify",action="store_true")
    parser.add_argument("--revision")
    parser.add_argument("--app",choices=("reeflatdev","reeflat"),required=True)
    for option in ("fnpack","elf","web","out"):
        parser.add_argument("--"+option,type=lambda value: Path(value).resolve(strict=True),required=True)
    package(parser.parse_args())
