# Build from the repository root with GNU Make.
.DEFAULT_GOAL := all
# Profiles share Cargo's ELF path. Finish objcopy before changing profiles.
.NOTPARALLEL:

ifeq ($(OS),Windows_NT)
SHELL := cmd.exe
.SHELLFLAGS := /d /c
endif

TARGET := aarch64-unknown-none-softfloat
CARGO ?= cargo
OBJCOPY ?= llvm-objcopy
PYTHON ?= $(if $(filter Windows_NT,$(OS)),python,python3)
CARGO_HOME ?= $(CURDIR)/.cargo-cache
export PYTHON CARGO_HOME
export CARGO_TARGET_DIR := $(CURDIR)/target

PROFILES := imx8mp secure el2 minimal default
CONFIGS := $(notdir $(wildcard configs/*_defconfig)) menuconfig guiconfig olddefconfig savedefconfig emit
.PHONY: all build run profiles $(PROFILES) $(CONFIGS) clean help

all: build

$(CONFIGS):
	"$(PYTHON)" tools/configure.py $@

profiles: $(PROFILES)

$(PROFILES): export RBOOT_BSP = qemu_virt
imx8mp: export RBOOT_BSP = imx8mp_evk
el2: export RBOOT_BSP = qemu_virt_el2
$(PROFILES): export RBOOT_CONFIG = configs/$(if $(filter el2 default,$@),qemu_virt,$@)_defconfig

# Preserve caller flags and encode the checkout path as a single argument.
BUILD_FLAGS := $(shell "$(PYTHON)" -c "import os; sep=chr(31); \
    flags=os.getenv('CARGO_ENCODED_RUSTFLAGS') or sep.join(os.getenv('RUSTFLAGS','').split()); \
    print((flags+sep if flags else '')+'--remap-path-prefix='+os.getcwd()+'=/rboot')")

build $(PROFILES): export CARGO_ENCODED_RUSTFLAGS := $(BUILD_FLAGS)

# Leave .config untouched when building a named profile.
build $(PROFILES): output = target/rboot$(if $(filter-out build default,$@),-$@).bin
build $(PROFILES):
	"$(CARGO)" build --locked --release --target $(TARGET)
	"$(OBJCOPY)" -O binary target/$(TARGET)/release/rboot $(output)
	@"$(PYTHON)" -c "import hashlib,pathlib; p=pathlib.Path('$(output)'); print(p, hashlib.sha256(p.read_bytes()).hexdigest())"

run: build
	"$(PYTHON)" tools/run.py $(ARGS)

clean:
	"$(CARGO)" clean --release --target $(TARGET)
	"$(PYTHON)" -c "from pathlib import Path; [Path(p).unlink(missing_ok=True) for p in 'target/rboot.bin $(foreach p,$(filter-out default,$(PROFILES)),target/rboot-$(p).bin)'.split()]"

help:
	@echo make / make run / make clean
	@echo Configuration: $(CONFIGS)
	@echo Firmware: profiles $(PROFILES)
	@echo Options: PYTHON CARGO OBJCOPY ARGS
