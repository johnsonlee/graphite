package jakarta.inject;

import java.lang.annotation.Retention;
import java.lang.annotation.RetentionPolicy;

/** A stand-in with the real annotation's name and retention: the fixture needs no framework jar. */
@Retention(RetentionPolicy.RUNTIME)
public @interface Named {
    String value() default "";
}
