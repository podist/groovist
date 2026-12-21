# R8 rules shipped to the app. Native code finds these classes and members by name.

# JNA: its native dispatcher looks classes and methods up reflectively.
-keep class com.sun.jna.** { *; }
-keep class * implements com.sun.jna.** { *; }
-dontwarn java.awt.**

# UniFFI-generated bindings: called from Rust through JNA.
-keep class io.github.groovist.app.core.** { *; }
