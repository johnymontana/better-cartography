// Better Cartography — proprietary, see app/LICENSE.
#import "DocumentCloseDecision.h"
#include <string.h>

void BCNotifyDocumentCloseDelegate(NSDocument *document, id delegate,
                                  SEL selector, void *context, BOOL shouldClose) {
    if (selector == NULL) return;
    NSMethodSignature *signature = [delegate methodSignatureForSelector:selector];
    // NSDocument.h specifies void(document, BOOL, void *). Check every supplied
    // argument before constructing the invocation; incompatible delegates are
    // programmer errors, just as they are for NSDocument's own implementation.
    BOOL valid = signature != nil && signature.numberOfArguments == 5 &&
        strcmp(signature.methodReturnType, @encode(void)) == 0 &&
        strcmp([signature getArgumentTypeAtIndex:2], @encode(id)) == 0 &&
        strcmp([signature getArgumentTypeAtIndex:3], @encode(BOOL)) == 0 &&
        strcmp([signature getArgumentTypeAtIndex:4], @encode(void *)) == 0;
    if (!valid) {
        [NSException raise:NSInvalidArgumentException
                    format:@"Invalid NSDocument close callback: %@", NSStringFromSelector(selector)];
    }
    NSInvocation *invocation = [NSInvocation invocationWithMethodSignature:signature];
    invocation.target = delegate;
    invocation.selector = selector;
    [invocation setArgument:&document atIndex:2];
    [invocation setArgument:&shouldClose atIndex:3];
    [invocation setArgument:&context atIndex:4];
    [invocation invoke];
}
