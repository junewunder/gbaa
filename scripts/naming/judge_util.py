import re


def snake(n):
    """One spelling style for every candidate."""
    n = re.sub(r"(?<=[a-z0-9])(?=[A-Z])|(?<=[A-Z])(?=[A-Z][a-z])", "_", n)
    return re.sub(r"_+", "_", n.lower()).strip("_")
