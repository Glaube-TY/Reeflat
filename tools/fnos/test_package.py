import io
import tarfile
import tempfile
from pathlib import Path
from unittest import TestCase, main
import package


class BundleTests(TestCase):
    def test_private_revision_only(self):
        version=package.package_version("reeflat",None)
        self.assertEqual(package.package_version("reeflatdev",None),version)
        self.assertEqual(package.package_version("reeflatdev","1"),version+"-1")
        for app,revision in [("reeflat","1"),*(("reeflatdev",v) for v in ("0","01","-1","1.2","1/2",""))]:
            with self.assertRaises(ValueError):
                package.package_version(app,revision)

    def test_rejects_unsafe_scripts(self):
        header = b"#!/bin/bash\nset -eu\numask 0077\n"
        package.script(header+b"exit 0\n")
        for invalid in [header+b"printenv", header+b"echo $password", header+b"exec $TRIM_APPDEST/service", b"\xef\xbb\xbf"+header, header.replace(b"\n",b"\r\n")]:
            with self.assertRaises(ValueError):
                package.script(invalid)

    def test_private_build_paths_even_at_chunk_boundaries(self):
        sample=b"x"*262140+b"Z:/"+b"Users/"+b"account/registry"
        with self.assertRaises(ValueError):
            package.check_member(io.BytesIO(sample),"reeflat-server")

    def test_rejects_private_files_and_paths(self):
        with tempfile.TemporaryDirectory() as folder:
            web=Path(folder)
            for key in ["../outside","ui/config","/host",r"folder\\entry","ICON.PNG",".env"]:
                (web/"inventory.json").write_text(package.json.dumps({key:"","index.html":""}))
                with self.assertRaises(ValueError):
                    package.web_files(web)
            with self.assertRaises(ValueError):
                package.elf(package.ROOT/"apps/ui/nsh.json")

    def test_disallows_extra_linked_or_missing_members(self):
        for name in ["cmd/main","secret","../outside","directory"]:
            with io.BytesIO() as stream:
                with tarfile.open(fileobj=stream,mode="w") as archive:
                    item=tarfile.TarInfo(name)
                    if name=="directory":
                        item.type=tarfile.SYMTYPE
                    archive.addfile(item)
                stream.seek(0)
                with tarfile.open(fileobj=stream) as archive,self.assertRaises(ValueError):
                    package.contents(archive,{"cmd/main":"bad"})


if __name__=="__main__":
    main()
