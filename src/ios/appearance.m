#import "bridge.h"

@interface OrgAppearance ()
@property(nonatomic, copy) NSDictionary *labels;
@property(nonatomic, copy) OrgEvent send;
@end

@implementation OrgAppearance {
    NSDictionary *_state;
    UIButton *_percent, *_small, *_big;
    UISwitch *_lines;
    UISegmentedControl *_theme;
}
- (instancetype)initWithLabels:(NSDictionary *)labels event:(OrgEvent)event {
    if ((self = [super initWithNibName:nil bundle:nil])) {
        _labels = [labels copy];
        _send = [event copy];
    }
    return self;
}
- (void)viewDidLoad {
    [super viewDidLoad];
    __weak typeof(self) weak = self;
    UIViewController *vc = self;
    vc.view.backgroundColor = UIColor.systemBackgroundColor;
    vc.title = self.labels[@"appearance"];
    vc.navigationItem.rightBarButtonItem =
        [[UIBarButtonItem alloc] initWithBarButtonSystemItem:UIBarButtonSystemItemClose
                                                      target:self
                                                      action:@selector(closeAppearance)];
    vc.navigationItem.rightBarButtonItem.accessibilityIdentifier = @"appearance-close";
    vc.navigationItem.rightBarButtonItem.accessibilityLabel = self.labels[@"close"];
    _small = OrgActionButton(@"textformat.size.smaller", self.labels[@"smaller"], ^{
        [weak changeSize:-1];
    });
    _big = OrgActionButton(@"textformat.size.larger", self.labels[@"larger"], ^{
        [weak changeSize:1];
    });
    _percent = OrgActionButton(nil, @"100%", ^{
        weak.send(@"size", @"2");
    });
    _percent.accessibilityLabel = self.labels[@"reset_size"];
    _theme = [[UISegmentedControl alloc]
        initWithItems:@[ self.labels[@"system"], self.labels[@"light"], self.labels[@"dark"] ]];
    [_theme addTarget:self action:@selector(setTheme:) forControlEvents:UIControlEventValueChanged];
    _lines = [UISwitch new];
    _lines.accessibilityLabel = self.labels[@"lines"];
    [_lines addTarget:self action:@selector(setLines:) forControlEvents:UIControlEventValueChanged];
    UIStackView *size = [[UIStackView alloc] initWithArrangedSubviews:@[ _small, _percent, _big ]];
    UIStackView *stack = [UIStackView new];
    stack.axis = UILayoutConstraintAxisVertical;
    stack.spacing = 6;
    for (NSArray *pair in @[
             @[ self.labels[@"size"], size ], @[ self.labels[@"theme"], _theme ],
             @[ self.labels[@"lines"], _lines ]
         ]) {
        UILabel *label = [UILabel new];
        label.text = pair[0];
        label.font = [UIFont preferredFontForTextStyle:UIFontTextStyleBody];
        label.adjustsFontForContentSizeCategory = YES;
        UIStackView *row = [[UIStackView alloc] initWithArrangedSubviews:@[ label, pair[1] ]];
        row.alignment = UIStackViewAlignmentCenter;
        row.distribution = UIStackViewDistributionEqualSpacing;
        if (UIContentSizeCategoryIsAccessibilityCategory(self.traitCollection.preferredContentSizeCategory)) {
            row.axis = UILayoutConstraintAxisVertical;
            row.alignment = UIStackViewAlignmentLeading;
        }
        [row.heightAnchor constraintGreaterThanOrEqualToConstant:46].active = YES;
        [stack addArrangedSubview:row];
    }
    for (UIButton *b in @[ _small, _big, _percent ]) {
        [b.widthAnchor constraintGreaterThanOrEqualToConstant:44].active = YES;
        [b.heightAnchor constraintGreaterThanOrEqualToConstant:44].active = YES;
    }
    [vc.view addSubview:stack];
    stack.translatesAutoresizingMaskIntoConstraints = NO;
    [NSLayoutConstraint activateConstraints:@[
        [stack.topAnchor constraintEqualToAnchor:vc.view.safeAreaLayoutGuide.topAnchor constant:8],
        [stack.leadingAnchor constraintEqualToAnchor:vc.view.layoutMarginsGuide.leadingAnchor],
        [stack.trailingAnchor constraintEqualToAnchor:vc.view.layoutMarginsGuide.trailingAnchor]
    ]];
    [self apply:_state];
}
- (void)presentFrom:(UIViewController *)presenter anchor:(UIBarButtonItem *)anchor {
    __weak typeof(self) weak = self;
    UINavigationController *nav = [[UINavigationController alloc] initWithRootViewController:self];

    if (anchor) {
        nav.modalPresentationStyle = UIModalPresentationPopover;
        nav.preferredContentSize = CGSizeMake(345, 212);
        nav.popoverPresentationController.barButtonItem = anchor;
    } else {
        nav.modalPresentationStyle = UIModalPresentationPageSheet;
        if (@available(iOS 16.0, *)) {
            nav.sheetPresentationController.detents = @[ [UISheetPresentationControllerDetent
                customDetentWithIdentifier:@"appearance"
                                  resolver:^CGFloat(
                                      id<UISheetPresentationControllerDetentResolutionContext> __unused ctx) {
                                      return UIContentSizeCategoryIsAccessibilityCategory(
                                                 weak.traitCollection.preferredContentSizeCategory)
                                                 ? 360
                                                 : 220;
                                  }] ];
            nav.sheetPresentationController.largestUndimmedDetentIdentifier = @"appearance";
        } else
            nav.sheetPresentationController.detents = @[ UISheetPresentationControllerDetent.mediumDetent ];
        nav.sheetPresentationController.prefersGrabberVisible = YES;
    }
    [presenter presentViewController:nav animated:YES completion:nil];
}
- (void)closeAppearance {
    [self dismissViewControllerAnimated:YES completion:nil];
}
- (void)apply:(NSDictionary *)state {
    _state = state;
    NSInteger size = [_state[@"size"] integerValue];
    [_percent setTitle:[NSString stringWithFormat:@"%@%%", _state[@"percent"]] forState:UIControlStateNormal];
    _small.enabled = size > 0;
    _big.enabled = size < 6;
    _theme.selectedSegmentIndex = [@[ @"system", @"light", @"dark" ] indexOfObject:_state[@"theme"]];
    [_lines setOn:[_state[@"lines"] boolValue] animated:NO];
}
- (void)changeSize:(NSInteger)delta {
    self.send(@"size", [@(MAX(0, MIN(6, [_state[@"size"] integerValue] + delta))) stringValue]);
}
- (void)setTheme:(UISegmentedControl *)s {
    self.send(@"theme", @[ @"system", @"light", @"dark" ][s.selectedSegmentIndex]);
}
- (void)setLines:(UISwitch *)s {
    self.send(@"lines", s.on ? @"1" : @"0");
}
@end
