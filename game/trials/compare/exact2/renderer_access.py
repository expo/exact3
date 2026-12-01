"""Expose the primitive specialization and read-only buffer handles in the external build."""
import re
import sys
from pathlib import Path


def write(path, body):
    if not path.exists() or path.read_text() != body:
        path.write_text(body)


def link(original, path):
    if not path.is_symlink():
        path.symlink_to(original)
    if path.resolve() != original.resolve():
        raise ValueError(f"choose a fresh comparison target for {original}")


def prepare(source, destination):
    src = destination / "src"
    src.mkdir(parents=True, exist_ok=True)
    # Cargo resolves path dependencies from the manifest containing them.
    manifest = re.sub(r'path = "([^"]+)"',
                      lambda m: f'path = "{(source / m[1]).resolve()}"',
                      (source / "Cargo.toml").read_text())
    write(destination / "Cargo.toml", manifest)
    link(source / "build.rs", destination / "build.rs")
    for original in (source / "src").iterdir():
        path = src / original.name
        if path.name == "lib.rs":
            write(path, original.read_text() + "\n/// Renderer selected by the primitive frame trial.\npub type FrameRenderer<const A: bool> = renderer::RendererWithAssets<A>;\n")
        elif path.name == "renderer.rs":
            access = Path(__file__).with_name("submitted.rs").read_text()
            write(path, original.read_text() + "\n" + access)
        else:
            link(original, path)


if __name__ == "__main__":
    prepare(*(Path(arg).resolve() for arg in sys.argv[1:]))
