# R8 rules for the app. Crash reports (PRV-9) must be readable from the F-Droid build, whose
# mapping file nobody keeps: shrink and optimize, but don't rename, so classes and methods
# keep their names. R8 still renumbers lines while optimizing; to map them back, build the
# same commit (builds are reproducible) and run retrace with its
# app/build/outputs/mapping/<variant>/mapping.txt.
-dontobfuscate
-keepattributes SourceFile,LineNumberTable
