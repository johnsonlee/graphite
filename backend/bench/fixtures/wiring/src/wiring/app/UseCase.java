package wiring.app;

import java.lang.annotation.Retention;
import java.lang.annotation.RetentionPolicy;
import org.springframework.stereotype.Service;

/** A stereotype of the application: a bean through the annotations it carries, two levels up. */
@Retention(RetentionPolicy.RUNTIME)
@Service
public @interface UseCase {
}
