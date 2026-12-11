#import "bridge.h"
#import <objc/runtime.h>

extern void OrgPrepareShare(NSDictionary *, void (^)(NSURL *, NSError *));
extern BOOL OrgPickDocument(void (^completion)(NSString *));
static id value(NSDictionary *dictionary, NSString *key) {
    id obj = dictionary[key];
    return obj == NSNull.null ? nil : obj;
}
UIButton *OrgActionButton(NSString *symbol, NSString *label, void (^action)(void)) {
    UIButton *b = [UIButton buttonWithType:UIButtonTypeSystem];
    if (symbol)
        [b setImage:[UIImage systemImageNamed:symbol] forState:UIControlStateNormal];
    else
        [b setTitle:label forState:UIControlStateNormal];
    b.accessibilityLabel = label;
    b.titleLabel.adjustsFontForContentSizeCategory = YES;
    [b addAction:[UIAction actionWithHandler:^(__kindof UIAction *__unused a) {
           action();
       }]
        forControlEvents:UIControlEventTouchUpInside];
    return b;
}
@interface OrgAccessibleRow : UIAccessibilityElement
@property(nonatomic, copy) void (^activate)(void);
@end
@implementation OrgAccessibleRow
- (BOOL)accessibilityActivate {
    if (!self.activate)
        return NO;
    self.activate();
    return YES;
}
@end

@interface OrgReaderChrome
    : UIView <UITableViewDelegate, UITableViewDataSource, UISearchBarDelegate, UIGestureRecognizerDelegate>
@property(nonatomic, weak) UIView *canvas;
@property(nonatomic, copy) OrgEvent send;
@property(nonatomic) CGFloat panThreshold;
@property(nonatomic, copy) BOOL (^proseAt)(double x, double y);
@property(nonatomic, copy) NSDictionary *labels;
- (void)apply:(NSDictionary *)state;
- (void)setup;
- (void)scrollBegan;
- (void)updateRows:(NSArray *)rows;
- (void)scrollEndedAtOffset:(uint64_t)offset;
@end

@implementation OrgReaderChrome {
    NSDictionary *_state, *_current;
    __weak UITouch *_undecidedTouch;
    CGPoint _touchOrigin;
    UINavigationBar *_bar;
    UINavigationItem *_nav;
    UITableView *_table;
    UISegmentedControl *_sections;
    UIButton *_unfocus;
    UISearchBar *_query;
    UIStackView *_findBar;
    UILabel *_count;
    UIButton *_previous, *_next, *_finish;
    OrgOverview *_deck;
    NSCache *_frames;
    UIView *_movingPage;
    CGRect _pageFrame, _cardFrame;
    UIView *_empty;
    UILabel *_status;
    UIButton *_cancelLoad;
    __weak OrgAppearance *_appearance;
    BOOL _outline, _sidebar, _focus, _finding, _wide, _deckShown, _pinching;
    CGFloat _sentTop, _sentSide, _sentScale;
    UIView *_accessiblePage;
    NSString *_errorPresented, *_navigationKey;
    NSArray *_displayedRecents;
    uint64_t _readingOffset;
}
- (void)didMoveToWindow {
    [super didMoveToWindow];
    OrgEndScrollFrames(self.canvas);
}
- (void)scrollBegan {
    OrgBeginScrollFrames(self.canvas);
}
- (void)setup {
    self.backgroundColor = UIColor.systemGroupedBackgroundColor;
    self.autoresizingMask = UIViewAutoresizingFlexibleHeight | UIViewAutoresizingFlexibleWidth;
    _accessiblePage = [UIView new];
    _accessiblePage.userInteractionEnabled = NO;
    [self addSubview:_accessiblePage];
    [NSNotificationCenter.defaultCenter addObserver:self
                                           selector:@selector(accessibilityChanged:)
                                               name:UIAccessibilityVoiceOverStatusDidChangeNotification
                                             object:nil];
    _frames = [NSCache new];
    _frames.countLimit = 8;
    _sidebar = YES;
    _bar = [UINavigationBar new];
    _nav = [[UINavigationItem alloc] init];
    [_bar setItems:@[ _nav ]];
    [self addSubview:_bar];
    _table = [[UITableView alloc] initWithFrame:CGRectZero style:UITableViewStyleInsetGrouped];
    _table.backgroundColor = UIColor.systemGroupedBackgroundColor;
    _table.delegate = self;
    _table.dataSource = self;
    _table.rowHeight = UITableViewAutomaticDimension;
    _table.estimatedRowHeight = 54;
    [self addSubview:_table];
    _sections =
        [[UISegmentedControl alloc] initWithItems:@[ self.labels[@"documents"], self.labels[@"outline"] ]];
    _sections.selectedSegmentIndex = 1;
    [_sections addTarget:self action:@selector(reloadList) forControlEvents:UIControlEventValueChanged];
    [self addSubview:_sections];
    __weak typeof(self) weak = self;
    _unfocus = OrgActionButton(@"arrow.down.right.and.arrow.up.left", self.labels[@"unfocus"], ^{
        [weak setFocus:NO];
    });
    UIButtonConfiguration *unfocusConfig = UIButtonConfiguration.tintedButtonConfiguration;
    unfocusConfig.image = [_unfocus imageForState:UIControlStateNormal];
    _unfocus.layer.cornerRadius = 20;
    _unfocus.clipsToBounds = YES;
    _unfocus.configuration = unfocusConfig;
    [self addSubview:_unfocus];
    if (@available(iOS 17.0, *)) {
        UIContentUnavailableConfiguration *configuration =
            UIContentUnavailableConfiguration.emptyConfiguration;
        configuration.image = [UIImage systemImageNamed:@"doc.text.magnifyingglass"];
        configuration.text = self.labels[@"empty"];
        configuration.secondaryText = self.labels[@"empty_hint"];
        _empty = [[UIContentUnavailableView alloc] initWithConfiguration:configuration];
    } else {
        UILabel *hint = [UILabel new];
        hint.numberOfLines = 0;
        hint.textAlignment = NSTextAlignmentCenter;
        hint.font = [UIFont preferredFontForTextStyle:UIFontTextStyleBody];
        hint.adjustsFontForContentSizeCategory = YES;
        hint.text = [NSString stringWithFormat:@"%@\n%@", self.labels[@"empty"], self.labels[@"empty_hint"]];
        _empty = hint;
    }
    _empty.userInteractionEnabled = NO;
    [self addSubview:_empty];
    _status = [UILabel new];
    _status.font = [UIFont preferredFontForTextStyle:UIFontTextStyleFootnote];
    _status.backgroundColor = UIColor.secondarySystemBackgroundColor;
    [self addSubview:_status];
    _cancelLoad = OrgActionButton(@"xmark.circle", self.labels[@"cancel"], ^{
        weak.send(@"cancelLoad", @"");
    });
    [self addSubview:_cancelLoad];
    _query = [UISearchBar new];
    _query.placeholder = self.labels[@"search"];
    _query.searchBarStyle = UISearchBarStyleMinimal;
    _query.delegate = self;
    _query.accessibilityIdentifier = @"reader-query";
    _count = [UILabel new];
    _count.font = [UIFont preferredFontForTextStyle:UIFontTextStyleCaption1];
    _previous = OrgActionButton(@"chevron.up", self.labels[@"previous"], ^{
        weak.send(@"previous", @"");
    });
    _next = OrgActionButton(@"chevron.down", self.labels[@"next"], ^{
        weak.send(@"next", @"");
    });
    _finish = OrgActionButton(@"checkmark", self.labels[@"done"], ^{
        [weak finishFind:YES];
    });
    UIButton *cancel = OrgActionButton(@"xmark", self.labels[@"cancel"], ^{
        [weak finishFind:NO];
    });
    _findBar =
        [[UIStackView alloc] initWithArrangedSubviews:@[ _query, _count, _previous, _next, _finish, cancel ]];
    for (UIButton *b in @[ _previous, _next, _finish, cancel ])
        [b.widthAnchor constraintGreaterThanOrEqualToConstant:44].active = YES;
    _findBar.alignment = UIStackViewAlignmentCenter;
    _findBar.backgroundColor = UIColor.systemBackgroundColor;
    [self addSubview:_findBar];
    self.multipleTouchEnabled = YES;
    UIPinchGestureRecognizer *pinch = [[UIPinchGestureRecognizer alloc] initWithTarget:self action:@selector(pinch:)];
    pinch.delegate = self;
    [self addGestureRecognizer:pinch];
    UIScreenEdgePanGestureRecognizer *edge = [[UIScreenEdgePanGestureRecognizer alloc] initWithTarget:self action:@selector(edge:)];
    edge.edges = UIRectEdgeLeft;
    edge.delegate = self;
    [self addGestureRecognizer:edge];
    [NSNotificationCenter.defaultCenter addObserver:self
                                           selector:@selector(checkpoint:)
                                               name:UIApplicationDidEnterBackgroundNotification
                                             object:nil];
    [NSNotificationCenter.defaultCenter addObserver:self
                                           selector:@selector(checkpoint:)
                                               name:UIApplicationWillResignActiveNotification
                                             object:nil];
    [NSNotificationCenter.defaultCenter addObserver:self
                                           selector:@selector(typeChanged:)
                                               name:UIContentSizeCategoryDidChangeNotification
                                             object:nil];
    [NSNotificationCenter.defaultCenter addObserver:self
                                           selector:@selector(memoryWarning:)
                                               name:UIApplicationDidReceiveMemoryWarningNotification
                                             object:nil];
}
// The native chrome is the touch target. UIKit arbitrates its gestures before
// ordinary touch sequences continue along the responder chain to GPUI.
- (void)touchesBegan:(NSSet<UITouch *> *)touches withEvent:(UIEvent *)event {
    UITouch *touch = touches.anyObject;
    _undecidedTouch = event.allTouches.count == 1 && touch.type == UITouchTypeDirect ? touch : nil;
    if (_undecidedTouch)
        _touchOrigin = [touch locationInView:self];
    // Forward contact immediately so touching moving text stops its inertia.
    [self.nextResponder touchesBegan:touches withEvent:event];
}
- (void)touchesMoved:(NSSet<UITouch *> *)touches withEvent:(UIEvent *)event {
    if (_undecidedTouch && [touches containsObject:_undecidedTouch]) {
        // GPUI locks a caught fling to the axis of its first move. Wait for
        // normal pan slop so a thumb landing slightly sideways can still scroll vertically.
        CGPoint p = [_undecidedTouch locationInView:self];
        if (hypot(p.x - _touchOrigin.x, p.y - _touchOrigin.y) <= self.panThreshold)
            return;
        _undecidedTouch = nil;
    }
    [self.nextResponder touchesMoved:touches withEvent:event];
}
- (void)touchesEnded:(NSSet<UITouch *> *)touches withEvent:(UIEvent *)event {
    _undecidedTouch = nil;
    [self.nextResponder touchesEnded:touches withEvent:event];
}
- (void)touchesCancelled:(NSSet<UITouch *> *)touches withEvent:(UIEvent *)event {
    _undecidedTouch = nil;
    [self.nextResponder touchesCancelled:touches withEvent:event];
}
- (void)accessibilityChanged:(NSNotification *)note {
    if (!UIAccessibilityIsVoiceOverRunning())
        _accessiblePage.accessibilityElements = nil;
    self.send(@"accessibilityChanged", @"");
}
- (void)updateRows:(NSArray *)rows {
    NSMutableArray *elements = [NSMutableArray array];
    for (NSDictionary *row in rows) {
        CGRect frame = CGRectMake([row[@"x"] doubleValue], [row[@"y"] doubleValue], [row[@"w"] doubleValue],
                                  [row[@"h"] doubleValue]);
        frame = CGRectIntersection(frame, self.contentRect);
        if (CGRectIsEmpty(frame))
            continue;
        if ([row[@"label"] length]) {
            OrgAccessibleRow *el = [[OrgAccessibleRow alloc] initWithAccessibilityContainer:_accessiblePage];
            el.accessibilityLabel = row[@"label"];
            el.accessibilityFrameInContainerSpace = frame;
            if ([row[@"heading"] boolValue]) {
                el.accessibilityTraits = UIAccessibilityTraitHeader | UIAccessibilityTraitButton;
                OrgEvent send = self.send;
                el.activate = ^{
                    send(@"toggleHeading", [row[@"block"] stringValue]);
                };
            } else
                el.accessibilityTraits = UIAccessibilityTraitStaticText;
            [elements addObject:el];
        }
    }
    if (UIAccessibilityIsVoiceOverRunning())
        _accessiblePage.accessibilityElements = elements;
}
- (void)checkpoint:(NSNotification *)note {
    self.send(@"checkpoint", @"");
}
- (void)typeChanged:(NSNotification *)note {
    [self setNeedsLayout];
}
- (void)memoryWarning:(NSNotification *)note {
    [_frames removeAllObjects];
}
- (UIViewController *)presenter {
    return self.window.rootViewController;
}
- (void)browse {
    [self browseReplacing:NO];
}
- (void)browseReplacing:(BOOL)replacing {
    __weak typeof(self) weak = self;
    OrgPickDocument(^(NSString *path) {
        if (path) {
            [weak capture];
            weak.send(replacing ? @"relink" : @"pick", path);
        }
    });
}
- (void)setFocus:(BOOL)flag {
    _focus = flag;
    [self refresh];
}
- (void)goBack {
    if (_finding) {
        [self finishFind:NO];
        return;
    }
    if (_deckShown) {
        [self hideDeck];
        return;
    }
    if (_focus) {
        [self setFocus:NO];
        return;
    }
    if (_outline) {
        _outline = NO;
        [self refresh];
        return;
    }
    [self capture];
    _focus = NO;
    self.send(@"home", @"");
}
- (void)edge:(UIScreenEdgePanGestureRecognizer *)g {
    if (g.state == UIGestureRecognizerStateEnded && [g translationInView:self].x > 65)
        [self goBack];
}
- (void)toggleOutline {
    if (_wide) {
        _sidebar = !_sidebar;
        _sections.selectedSegmentIndex = 1;
    } else
        _outline = !_outline;
    [self refresh];
    if (_outline || (_wide && _sidebar)) {
        NSArray *rows = self.rows;
        NSUInteger index = 0;
        while (index + 1 < rows.count && [rows[index + 1][@"offset"] unsignedLongLongValue] <= _readingOffset)
            ++index;
        if (rows.count)
            [_table scrollToRowAtIndexPath:[NSIndexPath indexPathForRow:index inSection:0]
                          atScrollPosition:UITableViewScrollPositionMiddle
                                  animated:NO];
    }
}
- (void)apply:(NSDictionary *)state {
    NSDictionary *old = _state;
    NSString *oldID = value(old, @"active"), *newID = value(state, @"active");
    BOOL switched = !(oldID == newID || [oldID isEqual:newID]);
    _state = state;
    _current = nil;
    for (NSDictionary *d in state[@"docs"])
        if ([d[@"id"] isEqual:newID]) {
            _current = d;
            break;
        }
    _readingOffset = [state[@"offset"] unsignedLongLongValue];
    self.backgroundColor = _current ? UIColor.clearColor : UIColor.systemGroupedBackgroundColor;
    if (switched) {
        [self becomeFirstResponder];
        _outline = NO;
        _finding = NO;
        _focus = NO;
        [_query resignFirstResponder];
        if (!newID)
            [self hideDeck];
    }
    if (![old[@"theme"] isEqual:state[@"theme"]]) {
        UIUserInterfaceStyle style = [state[@"theme"] isEqual:@"dark"]    ? UIUserInterfaceStyleDark
                                     : [state[@"theme"] isEqual:@"light"] ? UIUserInterfaceStyleLight
                                                                          : UIUserInterfaceStyleUnspecified;
        self.window.overrideUserInterfaceStyle = style;
        [_frames removeAllObjects];
    }
    if (_deckShown && ![[old[@"docs"] valueForKey:@"id"] isEqual:[state[@"docs"] valueForKey:@"id"]]) {
        [self hideDeck];
        if (newID)
            [self showDeck];
    }
    [self refresh];
    NSString *error = value(state, @"error");
    if (error && ![_errorPresented isEqual:error] && !self.presenter.presentedViewController) {
        _errorPresented = error;
        UIAlertController *alert = [UIAlertController alertControllerWithTitle:self.labels[@"unavailable"]
                                                                       message:error
                                                                preferredStyle:UIAlertControllerStyleAlert];
        __weak typeof(self) weak = self;
        if ([state[@"relink"] boolValue])
            [alert addAction:[UIAlertAction actionWithTitle:self.labels[@"retry"]
                                                      style:UIAlertActionStyleDefault
                                                    handler:^(UIAlertAction *__unused a) {
                                                        weak.send(@"retry", @"");
                                                    }]];
        if ([state[@"relink"] boolValue])
            [alert addAction:[UIAlertAction actionWithTitle:self.labels[@"relocate"]
                                                      style:UIAlertActionStyleDefault
                                                    handler:^(UIAlertAction *__unused a) {
                                                        [weak browseReplacing:YES];
                                                    }]];
        [alert addAction:[UIAlertAction actionWithTitle:self.labels[@"cancel"]
                                                  style:UIAlertActionStyleCancel
                                                handler:^(UIAlertAction *__unused a) {
                                                    weak.send(@"cancelLoad", @"");
                                                }]];
        [self.presenter presentViewController:alert animated:YES completion:nil];
    } else if (!error)
        _errorPresented = nil;
}
- (UIBarButtonItem *)item:(NSString *)symbol label:(NSString *)label action:(SEL)action {
    UIBarButtonItem *b = [[UIBarButtonItem alloc] initWithImage:[UIImage systemImageNamed:symbol]
                                                          style:UIBarButtonItemStylePlain
                                                         target:self
                                                         action:action];
    b.accessibilityLabel = label;
    return b;
}
- (void)refreshNavigation {
    NSString *key = [NSString
        stringWithFormat:@"%@/%d/%d", _current[@"id"] ?: @"home", _outline, [_state[@"outline"] count] > 0];
    if ([key isEqual:_navigationKey])
        return;
    _navigationKey = key;
    __weak typeof(self) weak = self;
    NSDictionary *l = self.labels;
    BOOL home = !_current;
    _nav.title = home ? l[@"library"] : nil;
    _bar.accessibilityValue = _current[@"name"];
    if (home) {
        _nav.leftBarButtonItem = nil;
        _nav.rightBarButtonItems = @[ [[UIBarButtonItem alloc] initWithTitle:l[@"browse"]
                                                                       style:UIBarButtonItemStylePlain
                                                                      target:self
                                                                      action:@selector(browse)] ];
    } else {
        _nav.leftBarButtonItem = [self item:@"chevron.backward" label:l[@"library"] action:@selector(goBack)];
        _nav.leftBarButtonItem.accessibilityIdentifier = @"reader-home";
        UIBarButtonItem *more = [self item:@"ellipsis.circle" label:l[@"more"] action:nil];
        more.menu = [UIMenu menuWithChildren:@[
            [UIAction actionWithTitle:l[@"overview"]
                                image:[UIImage systemImageNamed:@"square.stack"]
                           identifier:nil
                              handler:^(UIAction *__unused a) {
                                  [weak showDeck];
                              }],
            [UIAction actionWithTitle:l[@"find"]
                                image:[UIImage systemImageNamed:@"magnifyingglass"]
                           identifier:nil
                              handler:^(UIAction *__unused a) {
                                  [weak startFind];
                              }],
            [UIAction actionWithTitle:l[@"appearance"]
                                image:[UIImage systemImageNamed:@"textformat.size"]
                           identifier:nil
                              handler:^(UIAction *__unused a) {
                                  [weak appearance];
                              }],
            [UIAction actionWithTitle:l[@"share"]
                                image:[UIImage systemImageNamed:@"square.and.arrow.up"]
                           identifier:nil
                              handler:^(UIAction *__unused a) {
                                  [weak shareDocument];
                              }],
            [UIAction actionWithTitle:l[@"focus"]
                                image:[UIImage systemImageNamed:@"arrow.up.left.and.arrow.down.right"]
                           identifier:nil
                              handler:^(UIAction *__unused a) {
                                  [weak setFocus:YES];
                              }]
        ]];
        _nav.rightBarButtonItems =
            [_state[@"outline"] count]
                ? @[ more, [self item:@"list.bullet" label:(_outline?l[@"body"]:l[@"outline"]) action:@selector(toggleOutline)] ]
                : @[ more ];
    }
}
- (void)refresh {
    if (!_state)
        return;
    [self refreshNavigation];
    NSDictionary *l = self.labels;
    NSDictionary *find = value(_state, @"find");
    NSInteger count = [find[@"count"] integerValue];
    _count.text = count ? [NSString stringWithFormat:@"%@/%@", find[@"index"], find[@"count"]]
                        : (_query.text.length ? l[@"no_match"] : @"");
    _next.enabled = _previous.enabled = count > 1;
    _finish.enabled = count > 0;
    _status.text = [_state[@"loading"] boolValue] ? l[@"loading"] : nil;
    [_appearance apply:_state];
    [self reloadList];
    [self setNeedsLayout];
}
- (void)layoutSubviews {
    [super layoutSubviews];
    UIEdgeInsets insets = self.safeAreaInsets;
    CGRect safe = UIEdgeInsetsInsetRect(self.bounds, insets);
    BOOL wide = safe.size.width >= 740;
    if (wide != _wide) {
        _wide = wide;
        if (wide && _outline) {
            _sidebar = YES;
            _outline = NO;
        }
        _sections.selectedSegmentIndex = 1;
        [self refreshNavigation];
        [self reloadList];
    }
    CGFloat bar = _focus ? 0 : 48;
    BOOL home = !_current, side = _current && wide && _sidebar && !_focus;
    CGFloat sideWidth = side ? MIN(290, safe.size.width * .32) : 0;
    _bar.hidden = _focus || _finding || _deckShown;
    _bar.frame = CGRectMake(safe.origin.x, safe.origin.y, safe.size.width, bar);
    _findBar.hidden = !_finding || _deckShown;
    _findBar.frame = _bar.frame;
    CGRect body =
        CGRectMake(safe.origin.x, safe.origin.y + bar, safe.size.width, MAX(0, safe.size.height - bar));
    _table.hidden = _deckShown || (!home && !_outline && !side);
    _sections.hidden = !side || _deckShown;
    _sections.frame = CGRectMake(body.origin.x + 10, body.origin.y + 3, MAX(0, sideWidth - 20), 36);
    _table.frame = CGRectMake(body.origin.x, body.origin.y + (side ? 42 : 0),
                              side ? sideWidth : body.size.width, MAX(0, body.size.height - (side ? 42 : 0)));
    _empty.hidden = !home || [_state[@"recent"] count] || _deckShown;
    _empty.frame = CGRectInset(body, 23, 8);
    _unfocus.hidden = !_focus || _deckShown;
    _unfocus.frame = CGRectMake(CGRectGetMaxX(body) - 56, CGRectGetMaxY(body) - 50, 48, 44);
    _status.hidden = _cancelLoad.hidden = ![_state[@"loading"] boolValue];
    _status.frame = CGRectMake(body.origin.x, body.origin.y, body.size.width, 44);
    _cancelLoad.frame = CGRectMake(CGRectGetMaxX(body) - 44, body.origin.y, 44, 44);
    _deck.frame = safe;
    _accessiblePage.frame = self.bounds;
    _accessiblePage.accessibilityElementsHidden = home || _outline || _deckShown;
    CGFloat scale = [UIFont preferredFontForTextStyle:UIFontTextStyleBody].pointSize / 17.;
    if (_state && (bar != _sentTop || sideWidth != _sentSide || scale != _sentScale)) {
        _sentTop = bar;
        _sentSide = sideWidth;
        _sentScale = scale;
        NSData *data = [NSJSONSerialization dataWithJSONObject:@[ @(bar), @(sideWidth), @(scale) ]
                                                       options:0
                                                         error:nil];
        self.send(@"metrics", [[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding]);
    }
}
- (void)scrollEndedAtOffset:(uint64_t)offset {
    OrgEndScrollFrames(self.canvas);

    if (_readingOffset == offset)
        return;
    _readingOffset = offset;
    if (!_table.hidden && _current && !(_wide && _sections.selectedSegmentIndex == 0))
        [_table reloadRowsAtIndexPaths:_table.indexPathsForVisibleRows ?: @[]
                      withRowAnimation:UITableViewRowAnimationNone];
}
- (void)reloadList {
    NSArray *recents = _current ? nil : _state[@"recent"];
    if (recents && [_displayedRecents isEqual:recents])
        return;
    _displayedRecents = recents;
    [_table reloadData];
}
- (NSArray *)rows {
    return !_current                                        ? _state[@"recent"]
           : (_wide && _sections.selectedSegmentIndex == 0) ? _state[@"docs"]
                                                            : _state[@"outline"];
}
// The first recent is the continuation card. Both sections act on the same ordered history.
- (NSInteger)numberOfSectionsInTableView:(UITableView *)table {
    return !_current && self.rows.count > 1 ? 2 : 1;
}
- (NSString *)tableView:(UITableView *)table titleForHeaderInSection:(NSInteger)section {
    return !_current && self.rows.count ? self.labels[section == 0 ? @"continue" : @"recent"] : nil;
}
- (NSInteger)tableView:(UITableView *)v numberOfRowsInSection:(NSInteger)section {
    NSInteger count = self.rows.count;
    return _current ? count : section == 0 ? MIN(1, count) : count - 1;
}
- (NSInteger)rowIndex:(NSIndexPath *)path {
    return path.row + path.section;
}
- (UITableViewCell *)tableView:(UITableView *)v cellForRowAtIndexPath:(NSIndexPath *)i {
    NSDictionary *r = self.rows[[self rowIndex:i]];
    if (!_current && i.section == 0) {
        OrgContinueCell *card = [v dequeueReusableCellWithIdentifier:@"continue"]
                                  ?: [[OrgContinueCell alloc] initWithStyle:UITableViewCellStyleDefault reuseIdentifier:@"continue"];
        [card configureWithRecent:r labels:self.labels];
        return card;
    }
    NSString *identifier = @"reader-row";
    UITableViewCell *c = [v dequeueReusableCellWithIdentifier:identifier]
                             ?: [[UITableViewCell alloc] initWithStyle:UITableViewCellStyleSubtitle
                                                       reuseIdentifier:identifier];
    BOOL heading = r[@"offset"] != nil;
    c.textLabel.text = heading ? r[@"title"] : r[@"name"];
    c.textLabel.numberOfLines = heading ? 0 : 1;
    c.textLabel.font = [UIFont preferredFontForTextStyle:UIFontTextStyleBody];
    c.textLabel.adjustsFontForContentSizeCategory = YES;
    c.indentationLevel = heading ? MAX(0, [r[@"level"] integerValue] - 1) : 0;
    c.indentationWidth = 12;
    NSString *detail = [r[@"chapter"] length]
                           ? r[@"chapter"]
                           : [r[@"path"] stringByDeletingLastPathComponent].lastPathComponent;
    c.detailTextLabel.text =
        heading
            ? nil
            : ([r[@"copy"] boolValue] ? [NSString stringWithFormat:@"%@ · %@", self.labels[@"copy"], detail]
                                      : detail);
    c.imageView.image = heading ? nil : OrgDocumentIcon(r[@"name"]);
    BOOL active = heading && [r[@"offset"] unsignedLongLongValue] <= _readingOffset &&
                  ((NSUInteger)i.row + 1 == self.rows.count ||
                   [self.rows[i.row + 1][@"offset"] unsignedLongLongValue] > _readingOffset);
    c.accessoryType = active || [r[@"id"] isEqual:_current[@"id"]] ? UITableViewCellAccessoryCheckmark
                                                                   : UITableViewCellAccessoryNone;
    return c;
}
- (void)tableView:(UITableView *)v didSelectRowAtIndexPath:(NSIndexPath *)i {
    NSDictionary *r = self.rows[[self rowIndex:i]];
    if (!_current) {
        self.send(@"recent", [@([self rowIndex:i]) stringValue]);
    } else if (r[@"offset"]) {
        _outline = NO;
        self.send(@"jump", [r[@"offset"] stringValue]);
        [self refresh];
    } else {
        [self capture];
        self.send(@"select", r[@"id"]);
    }
}
- (UIContextMenuConfiguration *)tableView:(UITableView *)v
    contextMenuConfigurationForRowAtIndexPath:(NSIndexPath *)i
                                        point:(CGPoint)p {
    if (_current)
        return nil;
    NSDictionary *r = self.rows[[self rowIndex:i]];
    __weak typeof(self) weak = self;
    return [UIContextMenuConfiguration
        configurationWithIdentifier:nil
                    previewProvider:nil
                     actionProvider:^UIMenu *(NSArray *__unused suggested) {
                         return [UIMenu
                             menuWithTitle:r[@"path"]
                                  children:@[ [UIAction
                                               actionWithTitle:weak.labels[@"remove"]
                                                         image:[UIImage systemImageNamed:@"clock.badge.xmark"]
                                                    identifier:nil
                                                       handler:^(UIAction *__unused a) {
                                                           NSUInteger index = [weak.rows indexOfObject:r];
                                                           if (index != NSNotFound)
                                                               weak.send(@"remove", [@(index) stringValue]);
                                                       }] ]];
                     }];
}
- (void)startFind {
    _finding = YES;
    _outline = NO;
    _query.text = @"";
    self.send(@"find", @"");
    [self refresh];
    [_query becomeFirstResponder];
}
- (void)finishFind:(BOOL)accept {
    _finding = NO;
    [_query resignFirstResponder];
    self.send(accept ? @"finishFind" : @"cancelFind", @"");
    [self refresh];
}
- (void)searchBar:(UISearchBar *)bar textDidChange:(NSString *)q {
    if (!bar.searchTextField.markedTextRange)
        self.send(@"query", q);
}
- (void)searchBarSearchButtonClicked:(UISearchBar *)bar {
    self.send(@"next", @"");
}
- (BOOL)canBecomeFirstResponder {
    return YES;
}
- (NSArray<UIKeyCommand *> *)keyCommands {
    if (self.presenter.presentedViewController)
        return @[];
    if (!_current)
        return @[ [UIKeyCommand keyCommandWithInput:@"o"
                                      modifierFlags:UIKeyModifierCommand
                                             action:@selector(browse)] ];
    NSMutableArray *keys = [NSMutableArray array];
    for (NSArray *entry in @[
             @[ @"f", @(UIKeyModifierCommand), @"startFind" ], @[ @"o", @(UIKeyModifierCommand), @"browse" ],
             @[ UIKeyInputEscape, @0, @"goBack" ], @[ @"g", @(UIKeyModifierCommand), @"nextMatch" ],
             @[ @"g", @(UIKeyModifierCommand | UIKeyModifierShift), @"previousMatch" ],
             @[ @"\r", @(UIKeyModifierShift), @"previousMatch" ]
         ]) {
        [keys addObject:[UIKeyCommand keyCommandWithInput:entry[0]
                                            modifierFlags:[entry[1] integerValue]
                                                   action:NSSelectorFromString(entry[2])]];
    }
    return keys;
}
- (void)nextMatch {
    if (_finding)
        self.send(@"next", @"");
}
- (void)previousMatch {
    if (_finding)
        self.send(@"previous", @"");
}
- (void)shareDocument {
    __weak typeof(self) weak = self;
    OrgPrepareShare(_state[@"reference"], ^(NSURL *file, NSError *error) {
        OrgReaderChrome *host = weak;
        UIViewController *controller = host.presenter;
        if (!file) {
            if (controller && !controller.presentedViewController) {
                UIAlertController *alert =
                    [UIAlertController alertControllerWithTitle:weak.labels[@"unavailable"]
                                                        message:error.localizedDescription
                                                 preferredStyle:UIAlertControllerStyleAlert];
                [alert addAction:[UIAlertAction actionWithTitle:weak.labels[@"close"]
                                                          style:UIAlertActionStyleCancel
                                                        handler:nil]];
                [controller presentViewController:alert animated:YES completion:nil];
            }
            return;
        }
        void (^cleanup)(void) = ^{
            [NSFileManager.defaultManager removeItemAtURL:file.URLByDeletingLastPathComponent error:nil];
        };
        if (!controller || controller.presentedViewController) {
            cleanup();
            return;
        }
        UIActivityViewController *activity = [[UIActivityViewController alloc] initWithActivityItems:@[ file ]
                                                                               applicationActivities:nil];
        activity.completionWithItemsHandler = ^(UIActivityType __unused type, BOOL __unused done,
                                                NSArray *__unused items, NSError *__unused failure) {
            cleanup();
        };
        activity.popoverPresentationController.sourceView = weak;
        activity.popoverPresentationController.sourceRect = host->_bar.frame;
        [controller presentViewController:activity animated:YES completion:nil];
    });
}
- (void)appearance {
    if (self.presenter.presentedViewController)
        return;
    OrgAppearance *sheet = [[OrgAppearance alloc] initWithLabels:self.labels event:self.send];
    _appearance = sheet;
    [sheet apply:_state];
    [sheet presentFrom:self.presenter anchor:_wide ? _nav.rightBarButtonItems.firstObject : nil];
}
- (CGRect)contentRect {
    CGRect safe = UIEdgeInsetsInsetRect(self.bounds, self.safeAreaInsets);
    return CGRectMake(safe.origin.x + _sentSide, safe.origin.y + _sentTop,
                      MAX(1, safe.size.width - _sentSide), MAX(1, CGRectGetMaxY(self.bounds) - safe.origin.y - _sentTop));
}
- (UIView *)capture {
    if (!_current || _deckShown || _outline || _finding)
        return nil;
    CGRect rect = [self convertRect:self.contentRect toView:self.canvas];
    UIView *snapshot = [self.canvas resizableSnapshotViewFromRect:rect
                                               afterScreenUpdates:NO
                                                    withCapInsets:UIEdgeInsetsZero];
    if (snapshot) {
        snapshot.frame = CGRectMake(0, 0, rect.size.width, rect.size.height);
        [_frames setObject:snapshot forKey:_current[@"id"]];
    }
    return snapshot;
}
- (void)showDeck {
    [self beginOverview:NO];
}
- (void)beginOverview:(BOOL)interactive {
    if (!_current || _deckShown || _finding)
        return;
    UIView *frame = [self capture];
    UIView *page = UIAccessibilityIsReduceMotionEnabled() ? nil : [frame snapshotViewAfterScreenUpdates:NO];
    _deckShown = YES;
    __weak typeof(self) weak = self;
    _deck = [[OrgOverview alloc] initWithDocuments:_state[@"docs"]
                                            active:_current[@"id"]
                                            frames:_frames
                                            labels:self.labels
                                             event:^(NSString *cmd, NSString *key) {
                                                 if ([cmd isEqual:@"select"]) {
                                                     [weak selectCard:key];
                                                 } else
                                                     weak.send(cmd, key);
                                             }];
    [self addSubview:_deck];
    [self setNeedsLayout];
    [self layoutIfNeeded];
    [_deck revealCurrent];
    UICollectionViewCell *card = [_deck cardForDocument:_current[@"id"]];
    if (page && card) {
        _movingPage = page;
        page.userInteractionEnabled = NO;
        _pageFrame = self.contentRect;
        _cardFrame = [card convertRect:card.bounds toView:self];
        page.frame = _pageFrame;
        page.clipsToBounds = YES;
        [self addSubview:page];
        if (!interactive)
            [UIView animateWithDuration:.23
                delay:0
                options:UIViewAnimationOptionCurveEaseOut
                animations:^{
                    page.frame = self->_cardFrame;
                    page.layer.cornerRadius = 16;
                }
                completion:^(BOOL __unused done) {
                    [page removeFromSuperview];
                }];
    }
    UIAccessibilityPostNotification(UIAccessibilityScreenChangedNotification, _deck);
}
- (void)selectCard:(NSString *)key {
    UICollectionViewCell *card = [_deck cardForDocument:key];
    UIView *page = UIAccessibilityIsReduceMotionEnabled() ? nil : [card snapshotViewAfterScreenUpdates:NO];
    CGRect start = [card convertRect:card.bounds toView:self];
    [self hideDeck];
    self.send(@"select", key);
    if (!page)
        return;
    page.frame = start;
    page.userInteractionEnabled = NO;
    [self addSubview:page];
    [UIView animateWithDuration:.20
        animations:^{
            page.frame = self.contentRect;
            page.alpha = 0.;
        }
        completion:^(BOOL __unused done) {
            [page removeFromSuperview];
        }];
}
- (void)hideDeck {
    [_movingPage removeFromSuperview];
    _movingPage = nil;
    [_deck removeFromSuperview];
    _deck = nil;
    _deckShown = NO;
    _pinching = NO;
    [self setNeedsLayout];
    UIAccessibilityPostNotification(UIAccessibilityScreenChangedNotification, _nav.leftBarButtonItem);
}
- (BOOL)isProseAtPoint:(CGPoint)point {
    return CGRectContainsPoint(self.contentRect, point) && self.proseAt(point.x, point.y);
}
- (BOOL)gestureRecognizer:(UIGestureRecognizer *)g shouldReceiveTouch:(UITouch *)touch {
    if (!_current || self.presenter.presentedViewController)
        return NO;
    if ([g isKindOfClass:UIScreenEdgePanGestureRecognizer.class])
        return _deckShown || _outline || _finding || [self isProseAtPoint:[touch locationInView:self]];
    return !_deckShown && !_finding && !_outline && [_state[@"docs"] count] >= 2;
}
- (BOOL)gestureRecognizerShouldBegin:(UIGestureRecognizer *)g {
    if (![g isKindOfClass:UIPinchGestureRecognizer.class])
        return YES;
    CGPoint center = [g locationInView:self];
    return [self isProseAtPoint:center];
}
- (void)pinch:(UIPinchGestureRecognizer *)g {
    if (!_pinching &&
        (g.state == UIGestureRecognizerStateBegan || g.state == UIGestureRecognizerStateChanged) &&
        g.scale < .99) {
        [self beginOverview:YES];
        _pinching = YES;
    }
    if (!_pinching)
        return;
    CGFloat progress = MIN(1, MAX(0, (1 - g.scale) / .45));
    if (g.state == UIGestureRecognizerStateChanged && !UIAccessibilityIsReduceMotionEnabled()) {
        CGRect a = _pageFrame, b = _cardFrame;
        _movingPage.frame = CGRectMake(a.origin.x + (b.origin.x - a.origin.x) * progress,
                                       a.origin.y + (b.origin.y - a.origin.y) * progress,
                                       a.size.width + (b.size.width - a.size.width) * progress,
                                       a.size.height + (b.size.height - a.size.height) * progress);
        _movingPage.layer.cornerRadius = 16 * progress;
    } else if (g.state == UIGestureRecognizerStateEnded || g.state == UIGestureRecognizerStateCancelled ||
               g.state == UIGestureRecognizerStateFailed) {
        BOOL commit = g.state == UIGestureRecognizerStateEnded && progress >= .65;
        _pinching = NO;
        UIView *page = _movingPage;
        void (^finish)(BOOL) = ^(BOOL __unused done) {
            [page removeFromSuperview];
            if (!commit)
                [self hideDeck];
        };
        if (page)
            [UIView animateWithDuration:.15
                             animations:^{
                                 page.frame = commit ? self->_cardFrame : self->_pageFrame;
                             }
                             completion:finish];
        else
            finish(YES);
    }
}
@end

static char OrgHostKey;
void OrgAttachReader(void *view, NSString *labels, double panThreshold, OrgEvent command, BOOL (^proseAt)(double, double)) {
    UIView *canvas = (__bridge UIView *)view;
    OrgReaderChrome *host = objc_getAssociatedObject(canvas, &OrgHostKey);
    if (host)
        return;
    host = [[OrgReaderChrome alloc] initWithFrame:canvas.bounds];
    host.canvas = canvas;
    host.panThreshold = panThreshold;
    host.send = command;
    host.proseAt = proseAt;
    host.labels = [NSJSONSerialization JSONObjectWithData:[labels dataUsingEncoding:NSUTF8StringEncoding]
                                                  options:0
                                                    error:nil];
    [canvas addSubview:host];
    objc_setAssociatedObject(canvas, &OrgHostKey, host, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
    [host setup];
}
void OrgUpdateReader(void *view, NSString *json) {
    OrgReaderChrome *host = objc_getAssociatedObject((__bridge UIView *)view, &OrgHostKey);
    [host apply:[NSJSONSerialization JSONObjectWithData:[json dataUsingEncoding:NSUTF8StringEncoding]
                                                options:0
                                                  error:nil]];
}

void OrgReaderScrollBegan(void *view) {
    [(OrgReaderChrome *)objc_getAssociatedObject((__bridge UIView *)view, &OrgHostKey) scrollBegan];
}
void OrgReaderScrollEnded(void *view, uint64_t offset) {
    [(OrgReaderChrome *)objc_getAssociatedObject((__bridge UIView *)view, &OrgHostKey)
        scrollEndedAtOffset:offset];
}

bool OrgReaderNeedsAccessibility(void) { return UIAccessibilityIsVoiceOverRunning(); }
void OrgReaderRows(void *view, NSString *json) {
    OrgReaderChrome *host = objc_getAssociatedObject((__bridge UIView *)view, &OrgHostKey);
    [host updateRows:[NSJSONSerialization JSONObjectWithData:[json dataUsingEncoding:NSUTF8StringEncoding]
                                                     options:0
                                                       error:nil]];
}
