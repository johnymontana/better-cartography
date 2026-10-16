// Better Cartography — proprietary, see app/LICENSE.
#import "DocumentCloseDecision.h"
#include <string.h>
#include <stdatomic.h>

@implementation BCSnapshotAwareDocument {
    atomic_bool _bc_readingSnapshot;
}
- (instancetype)init {
    // NSDocument documents this designated initializer on its concurrent
    // opening queue. Keep that native boundary explicit for Swift subclasses.
    // A recovery initializer may already have set its read-context flag.
    return [super init];
}
- (BOOL)bc_readingSnapshot { return atomic_load(&_bc_readingSnapshot); }
- (void)bc_didInitializeContents {}
- (instancetype)initWithContentsOfURL:(NSURL *)url ofType:(NSString *)typeName error:(NSError **)error {
    self = [super initWithContentsOfURL:url ofType:typeName error:error];
    if (self != nil) [self bc_didInitializeContents];
    return self;
}
- (instancetype)initForURL:(NSURL * _Nullable)url withContentsOfURL:(NSURL *)contentsURL
                   ofType:(NSString *)typeName error:(NSError **)error {
    // This flag survives the designated init which AppKit invokes on self.
    // Only the synchronous initializer/read stack can observe it.
    atomic_store(&_bc_readingSnapshot, url == nil || ![url isEqual:contentsURL]);
    self = [super initForURL:url withContentsOfURL:contentsURL ofType:typeName error:error];
    if (self != nil) {
        atomic_store(&_bc_readingSnapshot, false);
        [self bc_didInitializeContents];
    }
    return self;
}
- (BOOL)revertToContentsOfURL:(NSURL *)url ofType:(NSString *)typeName error:(NSError **)error {
    BOOL previous = atomic_exchange(&_bc_readingSnapshot, true);
    BOOL result = [super revertToContentsOfURL:url ofType:typeName error:error];
    atomic_store(&_bc_readingSnapshot, previous);
    return result;
}
@end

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
