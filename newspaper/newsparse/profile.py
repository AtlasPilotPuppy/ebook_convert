"""A publication profile (profiles/<name>.toml): everything paper-specific the parser knows."""
import os
import pathlib
import re
import tomllib

NEVER = r"(?!)"
ROOT = pathlib.Path(__file__).resolve().parent.parent
# used when a profile says nothing: the common English wordings
JUMP_OUT = (r"(?i)(?:\bsee\b.{0,40}?\bon\s+page|\bcontinued\s+on(?:\s+page)?|\b(?:please\s+)?turn\s+to(?:\s+page)?)"
            r"\s+([A-Z]{0,2}\d+[A-Z]{0,2}|following page|next page)")
JUMP_IN = r"(?i)\b(?:continued\s+)?from\s+(?:page\s+([A-Z]{0,2}\d+[A-Z]{0,2})|preceding page)"
# the page label that closes an item in a digest column: "... end of the item. B2"
BRIEF_REF = r"(?<=[.?!”\"’)])\s*(?:\(?(?:Page\s+|P)\s?)?\b([A-Z]{1,2}\d{1,3})\)?$"
DEFAULTS = dict(body=NEVER, body_sizes=[11, 15], head=NEVER, head_min=20, drop=NEVER, jump_out=JUMP_OUT,
                jump_in=JUMP_IN, sections=NEVER, section_codes={}, caption_faces=[], caption_credit=None,
                skip_head=NEVER, pullquote=NEVER, teaser=NEVER, byline=None, byline_faces=[], deck_faces=[], jump_heads=[], brief_ref=BRIEF_REF)


class Profile(dict):
    __getattr__ = dict.__getitem__

    def face(self, key, fam, size):
        """Does (family, size) match the [[regex, smallest, largest], ...] list under key?"""
        return any(re.search(f, fam) and lo <= size <= hi for f, lo, hi in self[key])


def directories():
    env = os.environ.get("NEWS_PROFILES")
    return ([pathlib.Path(env)] if env else []) + [ROOT / "profiles"]


def find(name):
    """A profile by name, or by path to a .toml file."""
    path = pathlib.Path(name)
    if path.suffix == ".toml" and path.is_file():
        return path
    if re.fullmatch(r"[\w.-]+", name):
        for d in directories():
            if (d / f"{name}.toml").is_file():
                return d / f"{name}.toml"
    raise FileNotFoundError(f"no profile named {name!r}; draft one with tools/draft.py")


def make(values, name=""):
    p = Profile(DEFAULTS)
    p.update({k: v for k, v in values.items() if v not in (None, "")})
    p["name"] = name
    if p["caption_credit"]:
        p["credit_faces"] = [p["caption_credit"]]
    else:
        p["credit_faces"] = []
    return p


def load(name):
    path = find(name)
    return make(tomllib.loads(path.read_text()), path.stem)
