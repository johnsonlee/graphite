package org.springframework.beans.factory.annotation;

import java.lang.annotation.Retention;
import java.lang.annotation.RetentionPolicy;

/** A stand-in with the real annotation's name and retention: the fixture needs no framework jar. */
@Retention(RetentionPolicy.RUNTIME)
public @interface Qualifier {
    String value() default "";
}
