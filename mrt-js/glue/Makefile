# Compiles mrt_js.cpp and xpath/*.cpp into libmrt_js_glue.a, only what changed since the last build.
#
# build.rs runs this in a folder of its own under OUT_DIR, with these environment variables:
#   GLUE  the absolute path of this folder
#   CXX   the C++ compiler
# and these files, which it rewrites only when their content changes:
#   mrt_js.args, xpath.args  the compiler options, which the compiler reads itself (@file)
#   compiler.txt             the compiler's path and version, and the variables it reads
#
# GNU make 3.81, the version on macOS, must be able to run this.

# With spaces escaped, for make. The shell gets the path from the environment, quoted.
empty :=
glue := $(subst $(empty) ,\ ,$(GLUE))

# mrt_js.o first: it takes the longest. The sorted order keeps the archive reproducible.
xpath_sources := $(sort $(filter %.cpp,$(notdir $(wildcard $(glue)/xpath/*.cpp))))
xpath_objects := $(patsubst %.cpp,xpath_%.o,$(xpath_sources))
objects := mrt_js.o $(xpath_objects)

libmrt_js_glue.a: $(objects) objects.txt
	rm -f $@.tmp $(filter-out $(objects) $(objects:.o=.d),$(wildcard *.o *.d))
	ar crs $@.tmp $(objects)
	mv -f $@.tmp $@

# The list of objects, rewritten only when it changes: a source that is removed or renamed makes the
# archive again, although no object is newer.
objects.txt: FORCE
	@echo '$(objects)' | cmp -s - $@ || echo '$(objects)' > $@

# Compiles the source $(2) into $@ with the options in the file $(1).
#
# The object appears under its own name only when it is complete, and after its list of headers, so
# an interrupted build leaves nothing that counts as finished. It gets the time at which its compile
# started: a source that is edited during the compile is then newer, and the next build compiles it.
define compile
@touch $@.start
"$$CXX" @$(1) -MD -MP -MT $@ -MF $@.d.tmp -c "$$GLUE/$(2)" -o $@.tmp
@touch -r $@.start $@.tmp
@mv -f $@.d.tmp $(@:.o=.d)
@mv -f $@.tmp $@
@rm -f $@.start
endef

# The source is not listed here, because make 3.81 takes no path with a space in a pattern. A missing
# object is compiled anyway, and later the source is the first file in the object's .d file.
mrt_js.o: mrt_js.args compiler.txt
	$(call compile,mrt_js.args,mrt_js.cpp)

$(xpath_objects): xpath_%.o: xpath.args compiler.txt
	$(call compile,xpath.args,xpath/$*.cpp)

.SUFFIXES:
.PHONY: FORCE
FORCE:

# The source and the headers of each object, as the compiler listed them in the last build.
-include $(objects:.o=.d)
