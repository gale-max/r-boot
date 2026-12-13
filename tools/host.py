"""Run Linux utilities directly on Linux or through WSL on Windows."""
import os

LINUX = ["wsl.exe", "-d", os.getenv("RBOOT_WSL_DISTRO", "ubuntu-jammy"), "-e"] if os.name == "nt" else []
