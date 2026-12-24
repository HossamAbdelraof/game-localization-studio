# Localization Pipeline Build Steps

1. **Rust Core Development:** Implement the standalone Installer app and the Studio Tab component in Rust. Focus on safe backup and reliable file injection.
2. **Python PoC Refinement:** Refine the Python code in `studio/` into a robust, testable library for extraction and language detection.
3. **Translation Service Integration:** Implement the Agentic Harness integration layer, ensuring it uses the user-defined model provider.
4. **Data Layer:** Define and implement the database schema for storing packaged language data (.zip metadata).
5. **Testing:** Implement unit and integration tests for file injection/rollback and translation integrity.
6. **Final Assembly:** Package the Rust and Python components into a cohesive solution within the `studio/` directory structure.