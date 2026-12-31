import re


def tok(n):
    n = re.sub(r"([a-z0-9])([A-Z])", r"\1_\2", n).lower()
    return {re.sub(r"(?<=\w{3})s$", "", t) for t in re.split(r"[_\W]+", n) if t}


def f1(a, b):
    """Subtoken F1 of two names."""
    a, b = tok(a), tok(b)
    return 2 * len(a & b) / (len(a) + len(b)) if a and b else 0
