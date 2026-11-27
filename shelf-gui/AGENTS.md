# Iced UI design guide

UI is modularized as,

- app
- screens
- sections

App doesn't contain it's own UI.

App is devided into screens. Each screen is implemented inside it's own module folder.

Each screen is devided into section. Sections are implemnted inside it's own submodule file withing screen module.

Prefer declarative style for UI views.

Use stateless functions where repititions are required

Each screen owns and handles its own messages. The parent App delegates messages to the corresponding screen without interpreting or intercepting screen-specific behavior. Sections communicate through their owning screen rather than directly interacting with other sections.
