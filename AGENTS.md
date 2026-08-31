# AGENTS.md

This file provides guidance for agentic coding assistants working on this repository.

## Build, Test, and Lint Commands

### Build
```bash
# Build debug version
cargo build

# Build release version
cargo build --release
```

### Lint
```bash
# Run clippy (static analysis)
cargo clippy

# Run clippy with all warnings and suggestions
cargo clippy -- -W clippy::all -W clippy::pedantic

# Format code
cargo fmt

# Check formatting without modifying files
cargo fmt --check
```

### Test
```bash
# Run all tests
cargo test

# Run a specific test
cargo test test_name

# Run tests in verbose mode
cargo test -- --nocapture

# Run tests with output
cargo test -- --show-output

# Run tests matching a pattern
cargo test pattern_name
```

## Code Style Guidelines

### Imports
- Use `use std::` for standard library imports
- Group imports at the top of the file
- Example structure:
  ```rust
  use std::env;
  use std::fs::File;
  use std::io::{BufRead, BufReader};
  use std::process::Command;
  ```

### Naming Conventions
- Functions: snake_case (e.g., `run`, `main`)
- Variables: snake_case (e.g., `region`, `namespace`, `source_image`)
- Structs/Enums: PascalCase
- Constants: SCREAMING_SNAKE_CASE

### Types
- Use `String` for owned strings
- Use `&str` for string references when ownership isn't needed
- Use explicit type annotations when types aren't obvious from context

### Error Handling
- Use `expect()` for errors that should never occur
- Use `unwrap()` judiciously with clear comments when appropriate
- Prefer `expect("descriptive message")` over `unwrap()` for better error messages
- Example:
  ```rust
  let region = env::var("ALIYUN_REGION").expect("ALIYUN_REGION not set");
  ```

### String Formatting
- Use `format!` macro for string interpolation
- Use `println!` for user-facing output
- Use `join()` for combining array elements

### Pattern Matching
- Use match expressions for handling multiple cases
- Use guards in match arms when appropriate
- Example:
  ```rust
  match source_image.rsplit_once(':') {
      Some((name, tag)) if !name.contains('@') => (name.to_string(), Some(tag.to_string())),
      _ => (source_image.to_string(), None),
  }
  ```

### Comments
- Write comments in Chinese to match existing codebase
- Use `//` for single-line comments
- Place comments above the code they describe
- Add comments for complex logic and non-obvious operations

### Code Organization
- Keep functions focused on a single responsibility
- Use helper functions to reduce main function complexity
- Define functions before they are used in main()
- Example:
  ```rust
  fn run(cmd: &str, args: &[&str]) {
      // implementation
  }

  fn main() {
      // main logic
      run("docker", &["pull", source_image]);
  }
  ```

### External Dependencies
- This project currently has no external dependencies (only std lib)
- Before adding dependencies, verify they are truly necessary
- If adding dependencies, prefer well-maintained crates
- Update Cargo.toml accordingly

### Edition and Toolchain
- Rust edition: 2024
- Always use stable Rust toolchain
- Minimum supported version: Rust 1.91.1
- Toolchain: stable

### Environment Variables
- Use `env::var()` to read environment variables
- Always check for missing variables with `expect()`
- Document required environment variables in comments

### File I/O
- Use `File::open()` with `expect()` for required files
- Use `BufReader` for efficient line-by-line reading
- Handle empty lines and comments when parsing text files

### Command Execution
- Use `Command::new()` with `.args()` for subprocess execution
- Check command status and panic on failure for critical commands
- Log commands being executed with `println!` for transparency

## Testing Guidelines
- Add unit tests for helper functions in separate `#[cfg(test)]` modules
- Use descriptive test names that explain what is being tested
- Test edge cases and error conditions
- Keep tests independent and fast

## Commit Guidelines
- Before committing, run `cargo clippy` and fix warnings
- Run `cargo fmt` to ensure consistent formatting
- Run tests with `cargo test` to ensure nothing breaks
- Commit changes only when explicitly requested by the user
