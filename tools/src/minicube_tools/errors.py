"""Exceptions of minicube-tools."""

__all__ = ["MinicubeError"]


class MinicubeError(Exception):
    """Base exception of minicube-tools.

    The CLI shows the message of this exception without a traceback,
    because the user can correct the cause.
    """
