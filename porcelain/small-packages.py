"""Small packages for test-apps.sh, one for each thing that can go wrong: small-packages.py FOLDER. Needs rpmbuild."""
import io
import os
import subprocess
import sys
import tarfile

OUT = sys.argv[1]
os.makedirs(OUT, exist_ok=True)
PNG = bytes.fromhex(
    "89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c489"
    "0000000d49444154789c6360f8cfc000000301010018dd8db00000000049454e44ae426082"
)


def files(name):
    entry = f"[Desktop Entry]\nType=Application\nName=Test {name}\nExec={name} %U\nIcon={name}\nMimeType=x-scheme-handler/{name};\n"
    return {
        f"usr/bin/{name}": (0o755, b'#!/bin/sh\necho hello "$@"\n'),
        f"usr/share/applications/{name}.desktop": (0o644, entry.encode()),
        f"usr/share/icons/hicolor/64x64/apps/{name}.png": (0o644, PNG),
    }


def tar(inside):
    packed = io.BytesIO()
    with tarfile.open(fileobj=packed, mode="w:xz") as out:
        for path, (mode, data) in inside.items():
            info = tarfile.TarInfo("./" + path)
            info.size, info.mode = len(data), mode
            out.addfile(info, io.BytesIO(data))
    return packed.getvalue()


def deb(file, name, version, needs="", script=None, machine="all"):
    needs = f"Depends: {needs}\n" if needs else ""
    control = f"Package: {name}\nVersion: {version}\nArchitecture: {machine}\nMaintainer: x <x@example.org>\n{needs}Description: test\n"
    about = {"control": (0o644, control.encode())}
    if script:
        about["postinst"] = (0o755, f"#!/bin/sh\n{script}\n".encode())
    parts = [("debian-binary", b"2.0\n"), ("control.tar.xz", tar(about)), ("data.tar.xz", tar(files(name)))]
    with open(f"{OUT}/{file}.deb", "wb") as out:
        out.write(b"!<arch>\n")
        for part, data in parts:
            head = f"{part:<16}{0:<12}{0:<6}{0:<6}{100644:<8}{len(data):<10}`\n"
            out.write(head.encode() + data + b"\n" * (len(data) % 2))


def rpm(file, name, version, needs="", script=None, machine="noarch"):
    top = f"{OUT}/build-{file}"
    for path, (mode, data) in files(name).items():
        path = f"{top}/src/{path}"
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "wb") as out:
            out.write(data)
        os.chmod(path, mode)
    needs = f"Requires: {needs}\n" if needs else ""
    script = f"%post\n{script}\n" if script else ""
    with open(f"{top}/x.spec", "w") as spec:
        spec.write(
            f"Name: {name}\nVersion: {version}\nRelease: 1\nSummary: test\nLicense: MIT\n{needs}%description\ntest\n"
            f"%install\nmkdir -p %{{buildroot}}\ncp -a {top}/src/. %{{buildroot}}/\n{script}%files\n"
            + "".join(f"/{path}\n" for path in files(name))
        )
    build = ["rpmbuild", "-bb", "--quiet", "--target", machine, "--define", f"_topdir {top}", f"{top}/x.spec"]
    subprocess.run(build, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    os.rename(f"{top}/RPMS/{machine}/{name}-{version}-1.{machine}.rpm", f"{OUT}/{file}.rpm")


for make in (deb, rpm):
    make("small", "smallapp", "1.0")
    make("newer", "smallapp", "2.0")
    make("machine", "otherapp", "1.0", machine="s390x")
    make("unfit", "unfitapp", "1.0", "libnothing-like-this")
    make("driver", "driverapp", "1.0", "dkms")
    make("slow", "slowapp", "1.0", script="sleep 60")
# A script that fails stops only a .deb. rpm goes on, as Fedora's own packages expect it to.
deb("fails", "failsapp", "1.0", script="echo oh no >&2; exit 3")
