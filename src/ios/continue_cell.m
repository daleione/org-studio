#import "bridge.h"

UIImage *OrgDocumentIcon(NSString *name) {
    return [UIImage imageNamed:[name.pathExtension.lowercaseString isEqual:@"org"] ? @"reader-org" : @"reader-markdown"];
}

static UILabel *cardLabel(UIFontTextStyle style, UIColor *color) {
    UILabel *label = [UILabel new];
    label.font = [UIFont preferredFontForTextStyle:style];
    label.adjustsFontForContentSizeCategory = YES;
    label.numberOfLines = 0;
    label.textColor = color;
    return label;
}

@implementation OrgContinueCell {
    UIImageView *_icon;
    UILabel *_format, *_title, *_chapter, *_resume;
}
- (instancetype)initWithStyle:(UITableViewCellStyle)style reuseIdentifier:(NSString *)reuseIdentifier {
    if (!(self = [super initWithStyle:style reuseIdentifier:reuseIdentifier]))
        return nil;
    self.accessibilityIdentifier = @"reader-continue";
    self.isAccessibilityElement = YES;
    self.accessibilityTraits |= UIAccessibilityTraitButton;
    _icon = [UIImageView new];
    _icon.contentMode = UIViewContentModeScaleAspectFit;
    [_icon.widthAnchor constraintEqualToConstant:22].active = YES;
    [_icon.heightAnchor constraintEqualToConstant:22].active = YES;
    _format = cardLabel(UIFontTextStyleCaption1, UIColor.secondaryLabelColor);
    UIStackView *type = [[UIStackView alloc] initWithArrangedSubviews:@[_icon, _format]];
    type.alignment = UIStackViewAlignmentCenter;
    type.spacing = 8;
    _title = cardLabel(UIFontTextStyleTitle2, UIColor.labelColor);
    _title.font = [[UIFontMetrics metricsForTextStyle:UIFontTextStyleTitle2]
        scaledFontForFont:[UIFont systemFontOfSize:22 weight:UIFontWeightBold]];
    _chapter = cardLabel(UIFontTextStyleSubheadline, UIColor.secondaryLabelColor);
    _resume = cardLabel(UIFontTextStyleSubheadline, UIColor.tintColor);
    UIImageView *arrow = [[UIImageView alloc] initWithImage:[UIImage systemImageNamed:@"arrow.forward"]];
    [arrow setContentHuggingPriority:UILayoutPriorityRequired forAxis:UILayoutConstraintAxisHorizontal];
    UIStackView *action = [[UIStackView alloc] initWithArrangedSubviews:@[_resume, arrow]];
    action.alignment = UIStackViewAlignmentCenter;
    action.spacing = 8;
    UIStackView *stack = [[UIStackView alloc] initWithArrangedSubviews:@[type, _title, _chapter, action]];
    stack.axis = UILayoutConstraintAxisVertical;
    stack.spacing = 8;
    [stack setCustomSpacing:14 afterView:type];
    [stack setCustomSpacing:16 afterView:_chapter];
    stack.translatesAutoresizingMaskIntoConstraints = NO;
    [self.contentView addSubview:stack];
    self.contentView.directionalLayoutMargins = NSDirectionalEdgeInsetsMake(18, 18, 18, 18);
    UILayoutGuide *m = self.contentView.layoutMarginsGuide;
    [NSLayoutConstraint activateConstraints:@[
        [stack.leadingAnchor constraintEqualToAnchor:m.leadingAnchor],
        [stack.trailingAnchor constraintEqualToAnchor:m.trailingAnchor],
        [stack.topAnchor constraintEqualToAnchor:m.topAnchor],
        [stack.bottomAnchor constraintEqualToAnchor:m.bottomAnchor]
    ]];
    return self;
}
- (void)configureWithRecent:(NSDictionary *)recent labels:(NSDictionary *)labels {
    NSString *name = recent[@"name"];
    _icon.image = OrgDocumentIcon(name);
    _format.text = name.pathExtension.uppercaseString;
    _title.text = name.stringByDeletingPathExtension;
    _chapter.text = recent[@"chapter"];
    _chapter.hidden = !_chapter.text.length;
    _resume.text = labels[@"resume"];
    self.accessibilityLabel = name;
    self.accessibilityValue = _chapter.text;
    self.accessibilityHint = _resume.text;
}
@end
