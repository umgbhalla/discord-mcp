.PHONY: build run

build:
	@./scripts/blaze-build >&2

run: build
	@exec ./target/blaze/discord-mcp
