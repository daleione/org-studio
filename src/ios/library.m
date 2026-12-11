@import Foundation;

static NSURL *readerURL(NSDictionary *ref, NSURL *documents, NSError **error) {
    NSURL *url = nil;
    if ([ref[@"relative"] length]) {
        url = [documents URLByAppendingPathComponent:ref[@"relative"]];
    } else if ([ref[@"bookmark"] length]) {
        NSData *data = [[NSData alloc] initWithBase64EncodedString:ref[@"bookmark"] options:0];
        BOOL stale = NO;
        url = [NSURL URLByResolvingBookmarkData:data
                                        options:NSURLBookmarkResolutionWithoutUI
                                  relativeToURL:nil
                            bookmarkDataIsStale:&stale
                                          error:error];
    } else if ([ref[@"path"] length]) {
        url = [NSURL fileURLWithPath:ref[@"path"]];
    }
    return url;
}

// The share sheet may outlive the reader and its provider authorization.
// Give the activity a coordinated snapshot and release it on dismissal.
void OrgPrepareShare(NSDictionary *ref, void (^completion)(NSURL *, NSError *)) {
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        NSFileManager *fm = NSFileManager.defaultManager;
        NSError *error = nil;
        NSURL *url = readerURL(
            ref, [fm URLsForDirectory:NSDocumentDirectory inDomains:NSUserDomainMask].firstObject, &error);
        __block NSURL *snapshot = nil;
        __block NSError *copyError = nil;
        if (url) {
            BOOL scoped = [url startAccessingSecurityScopedResource];
            NSFileCoordinator *coordinator = [[NSFileCoordinator alloc] initWithFilePresenter:nil];
            [coordinator coordinateReadingItemAtURL:url
                                            options:0
                                              error:&error
                                         byAccessor:^(NSURL *source) {
                                             NSURL *folder = [fm.temporaryDirectory
                                                 URLByAppendingPathComponent:NSUUID.UUID.UUIDString
                                                                 isDirectory:YES];
                                             if (![fm createDirectoryAtURL:folder
                                                     withIntermediateDirectories:YES
                                                                      attributes:nil
                                                                           error:&copyError])
                                                 return;
                                             NSURL *dest = [folder
                                                 URLByAppendingPathComponent:source.lastPathComponent];
                                             if ([fm copyItemAtURL:source toURL:dest error:&copyError])
                                                 snapshot = dest;
                                             else
                                                 [fm removeItemAtURL:folder error:nil];
                                         }];
            if (scoped)
                [url stopAccessingSecurityScopedResource];
        }
        dispatch_async(dispatch_get_main_queue(), ^{
            completion(snapshot, error ?: copyError);
        });
    });
}

// The coordinator and security scope cover the complete read, including the
// document parser's relative resource lookups. Only validated imports survive.
NSString *OrgReadDocument(NSString *request, BOOL (^consume)(NSString *, NSString *)) NS_RETURNS_RETAINED {
    @autoreleasepool {
        NSDictionary *ref =
            [NSJSONSerialization JSONObjectWithData:[request dataUsingEncoding:NSUTF8StringEncoding]
                                            options:0
                                              error:nil];
        NSFileManager *fm = NSFileManager.defaultManager;
        NSURL *documents = [fm URLsForDirectory:NSDocumentDirectory inDomains:NSUserDomainMask].firstObject;
        NSError *error = nil;
        NSURL *url = readerURL(ref, documents, &error);
        if (!url)
            return error.localizedDescription
                       ?: [NSError errorWithDomain:NSCocoaErrorDomain code:NSFileNoSuchFileError userInfo:nil]
                              .localizedDescription;
        BOOL scoped = [url startAccessingSecurityScopedResource];
        __block NSError *fileError = nil;
        __block NSURL *staged = nil;
        __block BOOL accepted = NO;
        NSFileCoordinator *coordinator = [[NSFileCoordinator alloc] initWithFilePresenter:nil];
        [coordinator
            coordinateReadingItemAtURL:url
                               options:0
                                 error:&error
                            byAccessor:^(NSURL *source) {
                                NSMutableDictionary *result = [NSMutableDictionary dictionary];
                                NSURL *readURL = source;
                                NSString *path = source.URLByStandardizingPath.path;
                                NSString *root =
                                    [documents.URLByStandardizingPath.path stringByAppendingString:@"/"];
                                BOOL transient =
                                    [path hasPrefix:[root stringByAppendingString:@"Inbox/"]] ||
                                    [path hasPrefix:[[NSTemporaryDirectory() stringByStandardizingPath]
                                                        stringByAppendingString:@"/"]];
                                NSData *bookmark = nil;
                                if (!transient && ![path hasPrefix:root])
                                    bookmark =
                                        [source bookmarkDataWithOptions:NSURLBookmarkCreationMinimalBookmark
                                            includingResourceValuesForKeys:nil
                                                             relativeToURL:nil
                                                                     error:nil];
                                if ([path hasPrefix:root] && !transient) {
                                    result[@"relative"] = [path substringFromIndex:root.length];
                                } else if (bookmark) {
                                    result[@"bookmark"] = [bookmark base64EncodedStringWithOptions:0];
                                } else {
                                    NSString *relative =
                                        [@"Imports" stringByAppendingPathComponent:NSUUID.UUID.UUIDString];
                                    staged = [documents URLByAppendingPathComponent:relative isDirectory:YES];
                                    if (![fm createDirectoryAtURL:staged
                                            withIntermediateDirectories:YES
                                                             attributes:nil
                                                                  error:&fileError])
                                        return;
                                    readURL = [staged URLByAppendingPathComponent:source.lastPathComponent];
                                    if (![fm copyItemAtURL:source toURL:readURL error:&fileError])
                                        return;
                                    result[@"relative"] =
                                        [relative stringByAppendingPathComponent:source.lastPathComponent];
                                }
                                result[@"path"] = readURL.path;
                                NSData *data = [NSJSONSerialization dataWithJSONObject:result
                                                                               options:0
                                                                                 error:&fileError];
                                if (data)
                                    accepted = consume(readURL.path,
                                                       [[NSString alloc] initWithData:data
                                                                             encoding:NSUTF8StringEncoding]);
                            }];
        if (scoped)
            [url stopAccessingSecurityScopedResource];
        if (!accepted && staged)
            [fm removeItemAtURL:staged error:nil];
        return (error ?: fileError).localizedDescription;
    }
}
